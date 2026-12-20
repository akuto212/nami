"""Read Windows counters for a known process. No window text or command lines."""
import ctypes as c
from ctypes import wintypes as w
import json
import os
import time

kernel = c.WinDLL("kernel32", use_last_error=True)
kernel.OpenProcess.restype = w.HANDLE
pdh = c.WinDLL("pdh")


class Memory(c.Structure):
    _fields_ = [("cb", w.DWORD), ("faults", w.DWORD)] + [
        (name, c.c_size_t) for name in
        "peak_ws ws peak_paged paged peak_nonpaged nonpaged pagefile peak_pagefile private".split()]


class CounterValue(c.Structure):
    _fields_ = [("status", w.DWORD), ("value", c.c_double)]


class Item(c.Structure):
    _fields_ = [("name", w.LPWSTR), ("counter", CounterValue)]


class GPU:
    def __init__(self):
        self.query = w.HANDLE()
        self.engine = w.HANDLE()
        self.ok = (pdh.PdhOpenQueryW(None, 0, c.byref(self.query)) == 0
                   and pdh.PdhAddEnglishCounterW(self.query, r"\GPU Engine(*)\Utilization Percentage",
                                                  0, c.byref(self.engine)) == 0
                   and pdh.PdhCollectQueryData(self.query) == 0)

    def usage(self, pids):
        if not self.ok or pdh.PdhCollectQueryData(self.query):
            return None
        size, count = w.DWORD(), w.DWORD()
        def get(buffer):
            return pdh.PdhGetFormattedCounterArrayW(
                self.engine, 0x200 | 0x8000, c.byref(size), c.byref(count), buffer)
        get(None)
        if not size.value:
            return None
        buf = c.create_string_buffer(size.value)
        if get(buf):
            return None
        items = c.cast(buf, c.POINTER(Item))
        result = {}
        for i in range(count.value):
            name = items[i].name
            if name.startswith(tuple(f"pid_{pid}_" for pid in pids)) and items[i].counter.status in (0, 1):
                key = name.split("_engtype_")[-1]
                result[key] = result.get(key, 0) + round(items[i].counter.value, 5)
        return result

    def close(self):
        if self.query:
            pdh.PdhCloseQuery(self.query)


class Process:
    def __init__(self, pid):
        self.pid = pid
        self.handle = w.HANDLE(kernel.OpenProcess(0x410, False, pid))
        if not self.handle:
            raise c.WinError(c.get_last_error())

    def read(self):
        mem = Memory()
        mem.cb = c.sizeof(mem)
        times = (c.c_uint64 * 4)()
        io = (c.c_uint64 * 6)()
        handles = w.DWORD()
        if not (kernel.K32GetProcessMemoryInfo(self.handle, c.byref(mem), mem.cb)
                and kernel.GetProcessTimes(self.handle, *(c.byref(times, 8*i) for i in range(4)))
                and kernel.GetProcessIoCounters(self.handle, c.byref(io))
                and kernel.GetProcessHandleCount(self.handle, c.byref(handles))):
            raise c.WinError(c.get_last_error())
        return dict(cpu_s=(times[2]+times[3])/1e7, ws=mem.ws, private=mem.private,
                    peak_ws=mem.peak_ws, handles=handles.value, read=io[3], write=io[4], other=io[5])

    def close(self):
        kernel.CloseHandle(self.handle)


def measure(pids, output, seconds, running=lambda: True, phase=lambda: "unclassified", startup=False):
    processes = []
    gpu = GPU()
    try:
        for pid in pids:
            processes.append(Process(pid))
        with output.open("x", encoding="utf-8") as file:
            start = time.perf_counter()
            prev = None
            samples = [i/20 for i in range(20)] if startup else [0]
            for i in [*samples, *range(1, seconds+1)]:
                time.sleep(max(0, start+i-time.perf_counter()))
                if not running():
                    break
                t = time.perf_counter()-start
                try:
                    rows = [process.read() for process in processes]
                except OSError:
                    if not running():
                        break
                    raise
                row = {key:sum(item[key] for item in rows) for key in rows[0]}
                if prev:
                    row["cpu_pct"] = 100*(row["cpu_s"]-prev["cpu_s"])/(t-prev["time"])/os.cpu_count()
                row.update(time=t, phase=phase(), gpu=gpu.usage(pids) if i>=1 else None, processes=len(rows))
                print(json.dumps(row), file=file, flush=True)
                prev = row
    finally:
        gpu.close()
        for process in processes:
            process.close()


if __name__ == "__main__":
    import argparse
    from pathlib import Path
    args = argparse.ArgumentParser()
    args.add_argument("--seconds", type=int, required=True)
    args.add_argument("--output", type=Path, required=True)
    args.add_argument("pid", type=int, nargs="+")
    options = args.parse_args()
    measure(options.pid, options.output, options.seconds)
