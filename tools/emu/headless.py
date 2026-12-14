"""Run the portable Azahar on a separate, invisible Windows desktop.

Azahar is a desktop application: the harness starts it with ``SW_SHOWNOACTIVATE`` so it never
steals focus, but its window still pops up over whatever the user is doing on every boot.
Windows happily renders a window that lives on a *non-active* desktop (same GPU, same
swapchain, RPC and screenshots unchanged) and the user never sees it: it is not on their
desktop, not in their taskbar and not in Alt-Tab.

``extras.load()`` swaps ``az.subprocess`` for :class:`SubprocessProxy`; the only thing the
harness does with it is ``subprocess.Popen([EXE, ...])``, which then uses
``CreateProcessW(lpDesktop="winsta0\\<hidden desktop>")``.  Everything else (``subprocess.run``
for cleanup, ``DEVNULL`` ...) is forwarded unchanged to the real module.

Opt out with ``DQXI_EMU_VISIBLE=1`` (old visible window, for debugging) or
``DQXI_EMU_HEADLESS=0``.  Non-Windows platforms keep the normal ``subprocess.Popen``.
"""
from __future__ import annotations

import os
import subprocess
import sys
import time

_IS_WIN = sys.platform == "win32"
_ENV_OFF = ("0", "false", "no", "off")

_STATE: dict = {"desk": None, "name": None}


def visible_requested() -> bool:
    """True when the user asked for the old visible window (env opt-out)."""
    v = os.environ.get("DQXI_EMU_VISIBLE")
    if v is not None and v.strip().lower() not in ("", *_ENV_OFF):
        return True
    h = os.environ.get("DQXI_EMU_HEADLESS")
    if h is not None and h.strip().lower() in _ENV_OFF:
        return True
    return False


if _IS_WIN:
    import ctypes
    from ctypes import wintypes

    _user32 = ctypes.WinDLL("user32", use_last_error=True)
    _kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)

    _user32.CreateDesktopW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.LPVOID,
                                       wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID]
    _user32.CreateDesktopW.restype = wintypes.HANDLE
    _user32.OpenDesktopW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.BOOL,
                                     wintypes.DWORD]
    _user32.OpenDesktopW.restype = wintypes.HANDLE
    _user32.CloseDesktop.argtypes = [wintypes.HANDLE]
    _user32.CloseDesktop.restype = wintypes.BOOL

    class _STARTUPINFOW(ctypes.Structure):
        _fields_ = [
            ("cb", wintypes.DWORD),
            ("lpReserved", wintypes.LPWSTR),
            ("lpDesktop", wintypes.LPWSTR),
            ("lpTitle", wintypes.LPWSTR),
            ("dwX", wintypes.DWORD), ("dwY", wintypes.DWORD),
            ("dwXSize", wintypes.DWORD), ("dwYSize", wintypes.DWORD),
            ("dwXCountChars", wintypes.DWORD), ("dwYCountChars", wintypes.DWORD),
            ("dwFillAttribute", wintypes.DWORD), ("dwFlags", wintypes.DWORD),
            ("wShowWindow", wintypes.WORD), ("cbReserved2", wintypes.WORD),
            ("lpReserved2", ctypes.c_void_p),
            ("hStdInput", wintypes.HANDLE), ("hStdOutput", wintypes.HANDLE),
            ("hStdError", wintypes.HANDLE),
        ]

    class _PROCESS_INFORMATION(ctypes.Structure):
        _fields_ = [("hProcess", wintypes.HANDLE), ("hThread", wintypes.HANDLE),
                    ("dwProcessId", wintypes.DWORD), ("dwThreadId", wintypes.DWORD)]

    _kernel32.CreateProcessW.argtypes = [
        wintypes.LPCWSTR, wintypes.LPWSTR, wintypes.LPVOID, wintypes.LPVOID,
        wintypes.BOOL, wintypes.DWORD, wintypes.LPVOID, wintypes.LPCWSTR,
        ctypes.POINTER(_STARTUPINFOW), ctypes.POINTER(_PROCESS_INFORMATION)]
    _kernel32.CreateProcessW.restype = wintypes.BOOL
    _kernel32.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    _kernel32.WaitForSingleObject.restype = wintypes.DWORD
    _kernel32.GetExitCodeProcess.argtypes = [wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD)]
    _kernel32.GetExitCodeProcess.restype = wintypes.BOOL
    _kernel32.TerminateProcess.argtypes = [wintypes.HANDLE, wintypes.UINT]
    _kernel32.TerminateProcess.restype = wintypes.BOOL
    _kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    _kernel32.CloseHandle.restype = wintypes.BOOL

    _STILL_ACTIVE = 259
    _GENERIC_ALL = 0x10000000 | 0x000F0000 | 0x0001 | 0x0002 | 0x0004 | 0x0008 | 0x0010 | 0x0020 \
        | 0x0040 | 0x0080 | 0x0100  # GENERIC_ALL
    _DESKTOP_ALL = 0x01FF

    def _hidden_desktop() -> str:
        """Create (once per Python process) the invisible desktop; return its name."""
        if _STATE["name"]:
            return _STATE["name"]
        base = f"DQXI_Emu_{os.getpid()}"
        for n in range(8):
            name = base if n == 0 else f"{base}_{n}"
            h = _user32.CreateDesktopW(name, None, None, 0, _DESKTOP_ALL, None)
            if h:
                _STATE["desk"], _STATE["name"] = h, name
                return name
            if ctypes.get_last_error() == 5:  # access denied: already exists, try another name
                continue
            break
        # Last resort: any existing desktop we can open, else give up (visible window).
        return ""


class _HiddenPopen:
    """The subset of ``subprocess.Popen`` that ``az.Azahar`` uses, on the hidden desktop."""

    def __init__(self, args, startupinfo=None, cwd=None, **_kw):
        if isinstance(args, (str, bytes, os.PathLike)):
            args = [os.fspath(args)]
        args = [str(a) for a in args]
        desk = _hidden_desktop()
        if not desk:
            raise OSError("could not create the hidden emulator desktop")
        si = _STARTUPINFOW()
        si.cb = ctypes.sizeof(_STARTUPINFOW)
        si.lpDesktop = f"winsta0\\{desk}"
        # Keep the harness's SW_SHOWNOACTIVATE hint; the window is on the hidden desktop anyway.
        si.dwFlags = 0x00000001  # STARTF_USESHOWWINDOW
        si.wShowWindow = int(getattr(startupinfo, "wShowWindow", 4) or 4)
        pi = _PROCESS_INFORMATION()
        cmdline = ctypes.create_unicode_buffer(subprocess.list2cmdline(args))
        ok = _kernel32.CreateProcessW(args[0], cmdline, None, None, False, 0, None,
                                      cwd, ctypes.byref(si), ctypes.byref(pi))
        if not ok:
            raise OSError(ctypes.get_last_error(), f"CreateProcessW failed for {args[0]}")
        _kernel32.CloseHandle(pi.hThread)
        self._handle = pi.hProcess
        self.pid = int(pi.dwProcessId)
        self.returncode: int | None = None
        self.args = args

    def poll(self):
        if self.returncode is not None:
            return self.returncode
        code = wintypes.DWORD(0)
        if _kernel32.GetExitCodeProcess(self._handle, ctypes.byref(code)):
            if code.value != _STILL_ACTIVE:
                self.returncode = int(code.value)
        return self.returncode

    def wait(self, timeout=None):
        ms = 0xFFFFFFFF if timeout is None else max(0, int(timeout * 1000))
        _kernel32.WaitForSingleObject(self._handle, ms)
        return self.poll()

    def kill(self):
        if self.poll() is None:
            _kernel32.TerminateProcess(self._handle, 1)
        self.poll()

    terminate = kill

    def __repr__(self):
        return f"<_HiddenPopen pid={self.pid} returncode={self.returncode}>"

    def __del__(self):
        try:
            if getattr(self, "_handle", None):
                _kernel32.CloseHandle(self._handle)
                self._handle = None
        except Exception:
            pass


class SubprocessProxy:
    """Stand-in for the ``subprocess`` module inside ``az.py``: Popen goes to the hidden desktop."""

    def __init__(self, enabled: bool = True):
        self.enabled = enabled
        self._desktop = None

    def __getattr__(self, name):
        return getattr(subprocess, name)

    def Popen(self, args, **kw):
        if not self.enabled or not _IS_WIN:
            return subprocess.Popen(args, **kw)
        kw.pop("stdout", None)
        kw.pop("stderr", None)
        kw.pop("stdin", None)
        kw.pop("env", None)
        return _HiddenPopen(args, **kw)


def proxy() -> SubprocessProxy:
    """The proxy extras.load() installs as ``az.subprocess`` (also keeps the desktop handle)."""
    global _PROXY
    try:
        return _PROXY
    except NameError:
        _PROXY = SubprocessProxy(enabled=_IS_WIN and not visible_requested())
        return _PROXY
