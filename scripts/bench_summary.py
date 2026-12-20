"""Summarize the counters and lazy frame logs without recording any media metadata."""
import json
from pathlib import Path
import re
from statistics import median


def summarize(path):
    samples = [json.loads(row) for row in path.read_text().splitlines()]
    result, groups = {}, {}
    for prev, row in zip(samples, samples[1:]):
        if row["phase"] == prev["phase"]:
            groups.setdefault(row["phase"], []).append((prev, row))
    for phase, pairs in groups.items():
        seconds = sum(row["time"]-prev["time"] for prev, row in pairs)
        gpu = [row["gpu"]["3D"] for _, row in pairs if row.get("gpu") and "3D" in row["gpu"]]
        result[phase] = {
            "seconds": seconds, "samples": len(pairs),
            "cpu": sum((r["time"]-p["time"])*r["cpu_pct"] for p, r in pairs)/seconds,
            "cpu_peak": max(r["cpu_pct"] for _, r in pairs),
            "gpu_3d": sum(gpu)/len(gpu) if gpu else None,
            "handles": max(r["handles"] for _, r in pairs),
            "handles_delta": pairs[-1][1]["handles"] - pairs[0][0]["handles"],
            "processes": pairs[-1][1]["processes"],
        }
        for metric in ("ws", "private"):
            values = [r[metric] / 2**20 for _, r in pairs]
            result[phase][metric] = sum(values)/len(values)
            result[phase][metric+"_peak"] = max(values)
            result[phase][metric+"_delta"] = values[-1]-values[0]
        for metric in ("read", "write", "other"):
            result[phase][metric] = sum(r[metric]-p[metric] for p, r in pairs)
    log = path.with_suffix(".log")
    if log.exists():
        fps = {}
        current = None
        for line in log.read_text(encoding="utf-8").splitlines():
            if match := re.search(r"BENCH mark=(\w+) at_ms=(\d+) prev_ms=(\d+)", line):
                if current:
                    result.setdefault(current, {})["duration_ms"] = int(match[3])
                current = match[1]
                result.setdefault(current, {})["start_ms"] = int(match[2])
            elif current and (match := re.search("average frames per second: ([0-9.]+)", line)):
                fps.setdefault(current, []).append(float(match[1]))
            elif match := re.search(r"scroll_intervals_us=(\[.*\])", line):
                values = sorted(json.loads(match[1]))
                result["catalog"].update(scroll_tick_ms=median(values)/1000,
                                         scroll_tick_p95=values[int(len(values)*.95)]/1000)
        for phase, values in fps.items():
            if len(values)>2:
                result[phase]["fps"] = median(values[1:-1])
    return result


def aggregate(files):
    groups = {}
    for path in files:
        for phase, data in summarize(path).items():
            values = groups.setdefault(phase, {})
            for key, value in data.items():
                if value is not None:
                    values.setdefault(key, []).append(value)
    return {phase:{key:[round(n,4) for n in (median(v), min(v), max(v))] for key, v in data.items()}
            for phase, data in groups.items()}


if __name__ == "__main__":
    import sys
    for pattern in sys.argv[1:]:
        files = sorted(Path.cwd().glob(pattern))
        if not files:
            raise SystemExit("no traces for "+pattern)
        print(pattern, json.dumps(aggregate(files), indent=2))
