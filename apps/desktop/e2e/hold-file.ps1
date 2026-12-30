# Makes a file's disk look as one that does not answer: until this script reads a line, or ends,
# whoever opens $Path waits (a batch oplock, which Windows breaks only once its owner lets go of the
# file). Its folders and other files answer as always. Prints "held" when it holds it. Used by
# smoke.mjs's step about SDB-836.
param([Parameter(Mandatory)][string]$Path)

$ErrorActionPreference = "Stop"
Add-Type -TypeDefinition @"
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

public static class HeldFile {
    const uint GenericRead = 0x80000000, ShareAll = 7, OpenExisting = 3, Overlapped = 0x40000000;
    const uint RequestBatchOplock = 0x00090008;
    const int Pending = 997;

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern SafeFileHandle CreateFileW(string name, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool DeviceIoControl(SafeFileHandle file, uint code, IntPtr input, int inputSize, IntPtr output, int outputSize, IntPtr returned, IntPtr overlapped);

    // Both live as long as the process: the request is pending all that time.
    static SafeFileHandle file;
    static IntPtr overlapped;

    public static void Hold(string path) {
        file = CreateFileW(path, GenericRead, ShareAll, IntPtr.Zero, OpenExisting, Overlapped, IntPtr.Zero);
        if (file.IsInvalid) throw new Win32Exception();
        overlapped = Marshal.AllocHGlobal(64);
        for (int i = 0; i < 64; i++) Marshal.WriteByte(overlapped, i, 0);
        bool done = DeviceIoControl(file, RequestBatchOplock, IntPtr.Zero, 0, IntPtr.Zero, 0, IntPtr.Zero, overlapped);
        int error = Marshal.GetLastWin32Error();
        if (done || error != Pending) throw new Win32Exception(error);
    }
}
"@
[HeldFile]::Hold($Path)
[Console]::Out.WriteLine("held")
[void][Console]::In.ReadLine()
