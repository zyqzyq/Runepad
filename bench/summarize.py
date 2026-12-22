"""Summarize run.ps1 output without opening sessions, fixtures or process logs."""

import argparse
import json
import math
import re
import statistics
import sys
from pathlib import Path


APPS = ("Tauri", "Compare", "GPUI")
CASES = {
    "blank": "空白",
    "1": "1 MiB",
    "5": "5 MiB",
    "10": "10 MiB",
    "tabs32": "打开 32 个标签",
    "restore32": "恢复 32 个标签",
}
MULTI = {"tabs32", "restore32"}
TIMES = ("mainWindowMs", "readyMs", "firstEndMs", "firstMs", "reportMs")
IDLE = (
    "idleSeconds", "processes", "webviewProcesses", "workingSetMiB", "privateMiB",
    "cpuMs", "cpuPctOneCore", "gpu3dSumPct", "dedicatedMiB", "sharedMiB",
)
SERIES = tuple(
    action + suffix
    for action in ("edit", "cursor", "scroll", "switch")
    for suffix in ("Ms", "FrameMs")
)


def number(value):
    """An explicit allowlist of finite JSON numbers, excluding booleans."""
    if type(value) in (int, float) and 0 <= value < math.inf:
        return value
    return None


def read_object(file):
    try:
        obj = json.loads(file.read_text(encoding="utf-8-sig"))
    except (OSError, ValueError):
        return {}
    return obj if isinstance(obj, dict) else {}


def extract(index, app, case, row, report):
    """Never forward free-form messages, file names, epochs, PIDs or GPU IDs."""
    expected_tabs = 32 if case in MULTI else 1
    expected_chars = 16384 if case in MULTI else (0 if case == "blank" else int(case) << 20)
    valid = (
        row.get("round") == index and row.get("app") == app and row.get("case") == case
        and not row.get("error") and not report.get("error")
        and number(report.get("tabs")) == expected_tabs
        and number(report.get("chars")) == expected_chars
    )
    sample = {
        "round": index, "app": app, "case": case, "valid": valid,
        "tabs": number(report.get("tabs")), "chars": number(report.get("chars")),
        "focused": report.get("focused") if type(report.get("focused")) is bool else None,
        "stableTree": row.get("stablePids") is True,
        "edits": number(report.get("edits", 20)),
    }
    # Use the harness clock for process-relative timestamps. The JS report's
    # own readyMs is relative to document navigation, a different origin.
    for key in TIMES + IDLE:
        sample[key] = number((report if key == "firstMs" else row).get(key))
    frame = number(report.get("startFrameEpochMs"))
    start = number(row.get("startEpochMs"))
    if frame is not None and start is not None:
        sample["startFrameMs"] = number(frame - start)
    flags = report.get("editWindowActive")
    if isinstance(flags, list) and flags and all(type(v) is bool for v in flags):
        sample["editWindowActive"] = flags
    if type(report.get("checkpointDuringEdits")) is bool:
        sample["checkpointDuringEdits"] = report["checkpointDuringEdits"]
    for key in ("scrollStart", "scrollEnd", "scrollHeight", "viewportHeight",
                "switchesNeedingExtraFrames"):
        sample[key] = number(report.get(key))
    for key in SERIES:
        values = report.get(key)
        sample[key] = [number(x) for x in values] if isinstance(values, list) else []
    return sample


def collect(folder):
    for directory in sorted(folder.iterdir()):
        match = re.fullmatch(r"r([1-9]\d*)-(Tauri|Compare|GPUI)-(blank|1|5|10|tabs32)", directory.name)
        if not match or not directory.is_dir():
            continue
        index, app, group = match.groups()
        for case in (("tabs32", "restore32") if group == "tabs32" else (group,)):
            run = directory / case
            if not run.is_dir():
                continue
            row = read_object(run / "sample.json").get("summary")
            yield extract(int(index), app, case, row if isinstance(row, dict) else {},
                          read_object(run / "app.json"))


def round_metrics(sample):
    if not sample["valid"]:
        return {}
    metrics = {key: sample[key] for key in TIMES + IDLE}
    if not sample["stableTree"]:
        for key in ("cpuMs", "cpuPctOneCore", "gpu3dSumPct"):
            metrics[key] = None
    if sample["app"] == "Tauri" and not sample["webviewProcesses"]:
        # A partial tree would materially understate the WebView baseline.
        for key in IDLE:
            metrics[key] = None
    multi = sample["case"] in MULTI
    if multi:
        metrics["firstMs"] = metrics["firstEndMs"] = None
    for key in SERIES:
        if key.startswith("switch") != multi:
            continue
        if key.startswith("scroll"):
            if sample["case"] == "blank" or (
                (sample["scrollEnd"] or 0) <= (sample["scrollStart"] or 0)
            ):
                continue
        values = sample[key]
        expected = sample["edits"] if key.startswith("edit") else 20
        if len(values) == expected and expected and None not in values:
            metrics[key] = statistics.median(values)
    return metrics


def aggregate(samples):
    for case in CASES:
        for app in APPS:
            group = [s for s in samples if s["case"] == case and s["app"] == app]
            if not group:
                continue
            rounds = [round_metrics(s) for s in group if s["valid"]]
            counts, medians = {}, {}
            for key in TIMES + IDLE + SERIES:
                values = [r[key] for r in rounds if r.get(key) is not None]
                counts[key] = len(values)
                medians[key] = statistics.median(values) if values else None
            yield {
                "case": case, "app": app, "rounds": len(group), "valid": len(rounds),
                "focused": sum(s["valid"] and s["focused"] is True for s in group),
                "counts": counts, "medians": medians,
            }


def display(group, key):
    value = group["medians"][key]
    if value is None:
        return "—"
    digits = 2 if value >= 1 else 5
    text = f"{value:.{digits}f}".rstrip("0").rstrip(".")
    if text == "0" and value > 0:
        text = "<0.00001"
    count = group["counts"][key]
    return text if count == group["valid"] else f"{text}（n={count}）"


def table(groups, title, columns):
    print(f"\n### {title}\n")
    print("| 场景 | 版本 | " + " | ".join(columns) + " |")
    print("|---|---|" + "---:|" * len(columns))
    for group in groups:
        cells = [CASES[group["case"]], group["app"]]
        for column in columns.values():
            if callable(column):
                cells.append(column(group))
            else:
                parts = [display(group, key) for key in column.split()]
                cells.append("—" if all(p == "—" for p in parts) else " / ".join(parts))
        print("| " + " | ".join(cells) + " |")


def frame_tails(samples):
    """Pool only complete rounds. Use nearest rank for the 95th percentile."""
    for case in CASES:
        for app in APPS:
            rows = [(s, round_metrics(s)) for s in samples
                    if s["app"] == app and s["case"] == case]
            for action in ("edit", "cursor", "scroll", "switch"):
                key = action + "FrameMs"
                times = sorted(t for s, metrics in rows if key in metrics for t in s[key])
                if times:
                    yield {
                        "case": case, "app": app, "action": action,
                        "n": len(times), "over16_67": sum(t > 16.67 for t in times),
                        "p95": times[math.ceil(len(times) * .95) - 1], "max": times[-1],
                    }


def markdown(groups, tails, samples):
    print("## Windows Release 进程启动与编辑基准\n")
    print("运行前已读入程序文件并生成测试文件，结果不能代表冷启动。每轮先取操作耗时中位数，再对各轮等权取中位数。"
          "插桩报错、文件大小或标签数不匹配的轮次已排除。表中 — 表示未测或无有效值，n 仅在该指标有效轮数减少时标注。")
    table(groups, "启动与恢复（毫秒）", {
        "有效轮次": lambda g: f"{g['valid']}/{g['rounds']}",
        "就绪时获焦轮次": lambda g: str(g["focused"]),
        "首次检测到窗口": "mainWindowMs", "编辑器就绪": "readyMs",
        "首次写入完成": "firstEndMs", "首字符插入耗时": "firstMs",
    })
    print("\n前三个时间点从启动进程前计时。每 10 ms 轮询一次进程窗口句柄，首次检测到的可能是辅助窗口。"
          "编辑器就绪时间由程序记录。首字符通过编辑器 API 插入，未覆盖真实按键或输入法延迟。")
    table(groups, "编辑与切换（同步耗时 / 到帧回调的耗时，毫秒）", {
        "插入": "editMs editFrameMs", "移动光标": "cursorMs cursorFrameMs",
        "翻页滚动": "scrollMs scrollFrameMs", "切换标签": "switchMs switchFrameMs",
    })
    print("\n仅统计滚动结束位置向下移动的样本。帧回调包含同步操作时间，无法据此确定实际显示时刻。"
          "零值可能受计时器精度影响。")
    table(groups, "静置 2.5 秒后采样约 3 秒", {
        "进程 / WebView2": "processes webviewProcesses", "私有内存 MiB": "privateMiB",
        "工作集 MiB": "workingSetMiB", "CPU 时间 ms": "cpuMs", "单核 CPU %": "cpuPctOneCore",
        "3D 引擎合计 %": "gpu3dSumPct", "专用 / 共享显存 MiB": "dedicatedMiB sharedMiB",
    })
    print("\n内存取采样末端进程树合计，工作集可能重复计入共享页。CPU 以单个逻辑核心为 100%。"
          "3D 百分比为进程树对应引擎的占用之和，可能超过 100%。")
    print("\n### 操作到帧回调的长尾（毫秒）\n")
    print("以下按场景合并各轮的逐次记录，P95 取排序后第 ⌈0.95 × n⌉ 个值。"
          "16.67 ms 仅作参照，超过该值不等同于显示丢帧。\n")
    print("| 场景 | 版本 | 操作 | 次数 | 超过 16.67 ms | P95 | 最大值 |")
    print("|---|---|---|---:|---:|---:|---:|")
    labels = {"edit": "插入", "cursor": "光标", "scroll": "翻页", "switch": "切换"}
    for item in tails:
        print(f"| {CASES[item['case']]} | {item['app']} | {labels[item['action']]} | "
              f"{item['n']} | {item['over16_67']} | {item['p95']:.2f} | {item['max']:.2f} |")
    by_state = {}
    for sample in samples:
        flags = sample.get("editWindowActive", [])
        if not flags or len(flags) != len(sample["editFrameMs"]) or "editFrameMs" not in round_metrics(sample):
            continue
        for active, ms in zip(flags, sample["editFrameMs"]):
            by_state.setdefault((sample["case"], sample["app"], active), []).append(ms)
    if by_state:
        print("\n### 插入期间的窗口状态\n")
        print("按操作开始和回调时窗口是否均处于活动状态分组。上表保留所有样本。\n")
        print("| 场景 | 版本 | 两端都活动 | 次数 | P95 ms | 最大值 ms |")
        print("|---|---|---|---:|---:|---:|")
        for (case, app, active), times in by_state.items():
            times.sort()
            p95 = times[math.ceil(len(times) * .95) - 1]
            print(f"| {CASES[case]} | {app} | {'是' if active else '否'} | {len(times)} | {p95:.2f} | {times[-1]:.2f} |")


def main():
    parser = argparse.ArgumentParser(description="汇总 run.ps1 的独立结果目录并输出 Markdown")
    parser.add_argument("folder", type=Path)
    parser.add_argument("--json", "--out", "-o", type=Path, help="另存脱敏样本与汇总 JSON")
    args = parser.parse_args()
    if not args.folder.is_dir():
        parser.error("请提供 run.ps1 的结果目录")
    samples = list(collect(args.folder))
    if not samples:
        parser.error("未找到测试样本")
    groups = list(aggregate(samples))
    tails = list(frame_tails(samples))
    if args.json:
        args.json.write_text(json.dumps({"samples": samples, "groups": groups, "tails": tails},
                                        ensure_ascii=False, allow_nan=False, indent=2) + "\n",
                             encoding="utf-8")
    markdown(groups, tails, samples)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
