# Runepad 0.7.0 · Microsoft Store 更新素材包

包含中英文各五张真实截图、可直接粘贴的商店文本及首单优先的定价建议。仅准备本地素材，未上传、提交商店或调整价格。

## 怎样使用

1. 在 Partner Center 选择已有 Runepad 商品，为简体中文和英文分别进入商店信息页。
2. 按 01–05 顺序上传对应语言的五张 PNG。全部原图均为 1920×1080；无需放大或重新截图。
3. 从对应语言的纯文本目录复制字段。功能与关键词每行分别填写，截图 caption 按同样顺序逐张填写。
4. 商品名称保持 Runepad。不要把价格写进描述；价格在定价页面单独设置。
5. 核对实际上传包、审核状态、支持/隐私链接和最终地区价后，由你决定是否提交。

完整字段说明见[中文稿](<listing-zh-CN.md>)和[英文稿](<listing-en-US.md>)。定价与验收边界见[交付说明](<pricing-and-release.md>)。

## 素材结构

```text
screenshots/
  zh-CN/                         简体中文界面与示例
  en-US/                         英文界面与示例
    01-workspace.png             工作区 / Workspace
    02-focus.png                 专注模式 / Focus mode
    03-find-replace.png          查找替换 / Find and replace
    04-encoding.png              编码菜单 / Encodings
    05-tab-switcher.png          已开标签切换 / Open-tab switcher
text/
  zh-CN/
  en-US/
    name.txt
    short-description.txt
    description.txt
    features.txt
    whats-new.txt
    keywords.txt
    captions.txt
captions.csv                    图片路径与 caption 一一对应
capture-manifest.json           原始截图尺寸与摘要记录
qa-report.json                  图片和字段的校验结果
```

两个语言的截图目录具有相同的五个文件名。CSV 是供人工核对的清单，不是 Partner Center 批量导入模板。

## 本轮定价方向

你的目标是收入破零，因此推荐最低付费档的一次性购买：美国区 US$0.99；中国区核对后台最低付费档，如果允许相应自定义价格，可把 ¥6 作为目标。¥6 不是本轮已核实的商店档位。先不引入订阅或限时试用，也不做复杂折扣。

## 已检查与未检查

- 已检查：中英文真实界面、五个场景、10 张 PNG 格式/尺寸/摘要、文案长度，以及本地截图程序与 Store 包内程序一致。
- 未检查：Partner Center 实际上传文件、商店认证、线上价格、真实商店安装升级及完整功能回归。素材包不等于完成这些验收。
- 图片使用虚构的 Fieldnotes 示例与独立会话，不包含日常草稿。演示程序已正常关闭。
- 没有修改产品代码、签名、发布或提交 Git。工作区原有的打包及依赖锁文件变更保留原样。
