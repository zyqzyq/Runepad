// Drive real letter/selection keys through the active Windows IME. No
// clipboard, precomposed characters, direct WM_CHAR or synthetic IME packets.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class RunepadPinyin {
    [StructLayout(LayoutKind.Sequential)]
    struct Gui { public uint size, flags; public IntPtr active, focus, capture, menu, move, caret; public int x,y,r,b; }
    [StructLayout(LayoutKind.Sequential)]
    struct Key { public ushort vk, scan; public uint flags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Sequential)]
    struct Mouse { public int x, y; public uint data, flags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Explicit)]
    struct Event { [FieldOffset(0)] public Key key; [FieldOffset(0)] public Mouse mouse; }
    [StructLayout(LayoutKind.Sequential)]
    struct Input { public uint type; public Event ev; }
    [StructLayout(LayoutKind.Sequential)]
    struct Box { public int left,top,right,bottom; }
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, [Out] StringBuilder s, int n);
    [DllImport("user32.dll")] static extern IntPtr GetTopWindow(IntPtr h);
    [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr h, uint cmd);
    [DllImport("user32.dll")] static extern IntPtr MonitorFromWindow(IntPtr h, int flags);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Box rect);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, uint a, out int value, int size);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint t, ref Gui info);
    [DllImport("user32.dll")] static extern IntPtr GetKeyboardLayout(uint t);
    [DllImport("user32.dll")] static extern short GetAsyncKeyState(int vk);
    [DllImport("user32.dll")] static extern short GetKeyState(int vk);
    [DllImport("user32.dll")] static extern uint SendInput(uint count, Input[] input, int size);
    [DllImport("imm32.dll")] static extern IntPtr ImmGetDefaultIMEWnd(IntPtr h);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeoutW(IntPtr h, uint msg, UIntPtr wp, IntPtr lp,
        uint flags, uint timeout, out UIntPtr value);

    static bool Focused(Process child, IntPtr h) {
        uint t = GetWindowThreadProcessId(h, out uint pid);
        var gui = new Gui { size = (uint)Marshal.SizeOf<Gui>() };
        return !child.HasExited && pid == child.Id && t != 0 && h == GetForegroundWindow() &&
            GetGUIThreadInfo(t, ref gui) && gui.focus == h && gui.active == h && gui.menu == IntPtr.Zero;
    }
    public static void Focus(Process child, IntPtr h) {
        if (child.HasExited || GetWindowThreadProcessId(h, out uint pid) == 0 || pid != child.Id)
            throw new InvalidOperationException("No test window.");
        if (!Focused(child,h)) SetForegroundWindow(h);
        for (int i=0; i<900 && !child.HasExited && !Focused(child,h); i++) Thread.Sleep(50);
        if (!Focused(child,h)) throw new InvalidOperationException("Test window not focused. No keys sent.");
        uint t = GetWindowThreadProcessId(h, out _);
        if ((GetKeyboardLayout(t).ToInt64() & 0xffff) != 0x0804)
            throw new InvalidOperationException("Activate Simplified Chinese before starting this test.");
        if ((GetKeyState(20) & 1) != 0) throw new InvalidOperationException("Caps Lock must be off.");
    }
    public static int Mode(IntPtr h) {
        var ime = ImmGetDefaultIMEWnd(h);
        if (ime == IntPtr.Zero || SendMessageTimeoutW(ime, 0x283, new UIntPtr(1), IntPtr.Zero, 2, 500, out UIntPtr result) == IntPtr.Zero)
            return -1;
        return (int)(result.ToUInt64() & 1);
    }
    static void Press(Process child, IntPtr h, ushort vk, bool ctrl = false) {
        if (!Focused(child,h)) throw new InvalidOperationException("Focus lost. Input stopped.");
        foreach (int modifier in new int[] {16,17,18,91,92})
            if (GetAsyncKeyState(modifier) < 0) throw new InvalidOperationException("Modifier held. Input stopped.");
        var input = new Input[ctrl ? 4 : 2];
        for (int i=0;i<input.Length;i++) {
            input[i].type = 1;
            input[i].ev.key = new Key {
                vk = ctrl && (i == 0 || i == 3) ? (ushort)17 : vk,
                flags = i < input.Length/2 ? 0u : 2u
            };
        }
        if (!Focused(child,h) || SendInput((uint)input.Length,input,Marshal.SizeOf<Input>()) != input.Length)
            throw new InvalidOperationException("Test input interrupted.");
        Thread.Sleep(85);
    }
    public static void OpenSwitcher(Process child, IntPtr h) => Press(child,h,'P',true);
    public static void Type(Process child, IntPtr h, string keys) {
        foreach (char key in keys) {
            if (!((key >= 'A' && key <= 'Z') || (key >= '0' && key <= '9') || key == ' ' || key == 27 || key == 13))
                throw new InvalidOperationException("Unexpected test key.");
            Press(child, h, key);
        }
    }

    // No screenshot or UI text. Only consider visible, explicitly named
    // candidate surfaces of the active session's IME. Some Windows builds
    // draw candidates inside a shared host and expose no distinct HWND.
    public static string Candidate(Process child, IntPtr h) {
        if (!Focused(child,h)) throw new InvalidOperationException("Test input lost focus.");
        if (!GetWindowRect(h, out Box app)) return "unknown";
        var hosts = new HashSet<int>();
        foreach (var owner in new[]{"TextInputHost","ChsIME","ctfmon"})
            foreach (var proc in Process.GetProcessesByName(owner)) {
                using(proc) if (proc.SessionId == child.SessionId) hosts.Add(proc.Id);
            }
        string status = "unknown";
        var seen = new HashSet<IntPtr>();
        for (var other=GetTopWindow(IntPtr.Zero); other!=IntPtr.Zero && seen.Add(other); other=GetWindow(other,2)) {
            GetWindowThreadProcessId(other, out uint id);
            if (!hosts.Contains((int)id) || !IsWindowVisible(other)) continue;
            var name = new StringBuilder(256);
            GetClassNameW(other,name,256);
            if (name.ToString().IndexOf("candidate", StringComparison.OrdinalIgnoreCase) < 0 ||
                DwmGetWindowAttribute(other,14,out int cloaked,4) != 0 || cloaked != 0 ||
                !GetWindowRect(other, out Box box) || box.right <= box.left || box.bottom <= box.top) continue;
            if (status != "unknown") return "ambiguous";
            status = MonitorFromWindow(other,0) == MonitorFromWindow(h,0) &&
                box.left >= app.left && box.left < app.right && box.top >= app.top && box.top < app.bottom
                ? "inside window" : "outside window";
        }
        return status;
    }
}
