// Test process helpers only. No system display settings are changed.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;

public static class RunepadDesktop {
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect {
        public int Left, Top, Right, Bottom;
        public int Width => Right - Left;
        public int Height => Bottom - Top;
        public int Delta(Rect other) =>
            Math.Max(Math.Max(Math.Abs(Left - other.Left), Math.Abs(Top - other.Top)),
                     Math.Max(Math.Abs(Width - other.Width), Math.Abs(Height - other.Height)));
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct Info { public int Size; public Rect Display, Work; public int Flags; }
    public struct Screen { public IntPtr Id; public Rect Work; public uint Dpi; public bool Primary; }
    private delegate bool Visit(IntPtr monitor, IntPtr dc, IntPtr bounds, IntPtr user);
    [DllImport("user32.dll")] private static extern bool EnumDisplayMonitors(IntPtr dc, IntPtr clip, Visit visit, IntPtr data);
    [DllImport("user32.dll")] private static extern bool GetMonitorInfoW(IntPtr monitor, ref Info info);
    [DllImport("shcore.dll")] private static extern int GetDpiForMonitor(IntPtr monitor, int type, out uint x, out uint y);
    [DllImport("user32.dll")] private static extern IntPtr MonitorFromWindow(IntPtr hwnd, int option);
    [DllImport("user32.dll")] private static extern uint GetDpiForWindow(IntPtr hwnd);
    [DllImport("user32.dll")] private static extern bool GetWindowRect(IntPtr hwnd, out Rect bounds);
    [DllImport("user32.dll")] private static extern bool GetClientRect(IntPtr hwnd, out Rect bounds);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll")] private static extern bool SetWindowPos(IntPtr hwnd, IntPtr after, int x, int y, int w, int h, int flags);
    [DllImport("user32.dll")] private static extern bool ShowWindowAsync(IntPtr hwnd, int cmd);
    [DllImport("user32.dll")] private static extern bool IsZoomed(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);

    public static IntPtr Window(Process child) {
        child.Refresh();
        var hwnd = child.MainWindowHandle;
        if (child.HasExited || hwnd == IntPtr.Zero || GetWindowThreadProcessId(hwnd, out uint pid) == 0 ||
            pid != child.Id) throw new InvalidOperationException("Fixture window ownership changed.");
        return hwnd;
    }
    public static Screen[] Screens() {
        var result = new List<Screen>();
        if (!EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, (m, dc, rect, u) => {
            var info = new Info { Size = Marshal.SizeOf<Info>() };
            if (!GetMonitorInfoW(m, ref info) || GetDpiForMonitor(m, 0, out uint dpi, out _) != 0) return false;
            result.Add(new Screen { Id = m, Work = info.Work, Dpi = dpi, Primary = (info.Flags & 1) != 0 });
            return true;
        }, IntPtr.Zero)) throw new InvalidOperationException("Display enumeration failed.");
        return result.ToArray();
    }
    public static bool On(Process child, Screen screen) {
        var h = Window(child);
        return MonitorFromWindow(h, 0) == screen.Id && GetDpiForWindow(h) == screen.Dpi;
    }
    public static Rect Bounds(Process child) {
        if (!GetWindowRect(Window(child), out Rect rect)) throw new InvalidOperationException("No bounds.");
        return rect;
    }
    public static Rect Client(Process child) {
        if (!GetClientRect(Window(child), out Rect rect)) throw new InvalidOperationException("No client area.");
        return rect;
    }
    public static void Move(Process child, Screen screen, int width, int height) {
        int x = screen.Work.Left + (screen.Work.Width - width) / 2;
        int y = screen.Work.Top + (screen.Work.Height - height) / 2;
        if (!SetWindowPos(Window(child), IntPtr.Zero, x, y, width, height, 0x14))
            throw new InvalidOperationException("Could not move the test window.");
    }
    public static void Maximize(Process child, bool value) { ShowWindowAsync(Window(child), value ? 3 : 9); }
    public static bool Maximized(Process child) => IsZoomed(Window(child));
}
