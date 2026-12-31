"""Offline two-machine worksheet. Keep simulated and real trials in separate files."""
import argparse
from collections import Counter, defaultdict
import csv
from itertools import product
from math import ceil
from pathlib import Path
import re
from statistics import median


HEADER = ["direction", "mode", "trial", "route", "first_frame_ms", "failure_stage"]
GROUPS = tuple(product(("mac-win", "win-mac"), ("auto", "force-turn")))
COUNT = 20
DIRECT = ("ipv4", "ipv6")
RELAY = ("turn", "turn-udp", "turn-tcp", "turn-tls")
STAGES = ("directory", "signaling", "ice", "security", "approval", "capture", "first-frame", "unknown")


def init(path):
    with path.open("x", encoding="utf-8", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(HEADER)
        for direction, mode in GROUPS:
            for number in range(1, COUNT + 1):
                writer.writerow([direction, mode, number, "", "", ""])


def read_trials(path):
    groups = {group: {} for group in GROUPS}
    with path.open(encoding="utf-8-sig", newline="") as file:
        reader = csv.reader(file, strict=True)
        if next(reader, None) != HEADER:
            raise ValueError("表头与模板不符")
        for row in reader:
            # Never include cell contents in errors or accept a free-text field.
            invalid = ValueError(f"第 {reader.line_num} 行格式无效或序号重复")
            if len(row) != len(HEADER):
                raise invalid
            direction, mode, number, route, ms, failure = row
            group = groups.get((direction, mode))
            if group is None or not re.fullmatch(r"[1-9][0-9]{0,2}", number):
                raise invalid
            number = int(number)
            if number in group or (route and route not in DIRECT + RELAY):
                raise invalid
            if mode == "force-turn" and route in DIRECT:
                raise invalid
            if failure:
                if ms or failure not in STAGES:
                    raise invalid
            elif route or ms:
                if not route or not re.fullmatch(r"[1-9][0-9]{0,5}", ms):
                    raise invalid
            group[number] = (route, int(ms) if ms else None, failure)
    return groups


def summary(path):
    lines = ["仅统计手填记录，无法验证来源。模拟数据不计入实机验收。"]
    for (direction, mode), group in read_trials(path).items():
        times = defaultdict(list)
        failures = Counter()
        for route, ms, stage in group.values():
            if ms:
                times[route].append(ms)
            elif stage:
                failures[stage] += 1
        successes = sum(map(len, times.values()))
        attempts = successes + failures.total()
        missing = max(COUNT, max(group, default=0)) - attempts
        rate = f"{successes / attempts:.1%}" if attempts else "—"
        lines.append(f"{direction} {mode}  成功 {successes}/{attempts} ({rate})  缺测 {missing}")
        if mode == "auto":
            direct = sum(len(times.get(route, [])) for route in DIRECT)
            lines.append(f"  直连出画 {direct}  需补直连 {max(0, COUNT - direct)}")
        for route, samples in sorted(times.items()):
            samples.sort()
            n = len(samples)
            p95 = samples[ceil(n * 0.95) - 1]
            lines.append(f"  {route}  n={n}  首帧中位 {median(samples):g} ms  P95 {p95} ms")
        if failures:
            lines.append("  失败 " + " ".join(f"{k}={v}" for k, v in sorted(failures.items())))
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser(description=__doc__, epilog=(
        f"Routes: {', '.join(DIRECT + RELAY)}. Enter positive integer ms or one failure stage: "
        f"{', '.join(STAGES)}. Append rows starting at 21 for extra trials."
    ))
    parser.add_argument("action", choices=("init", "summary"))
    parser.add_argument("file", type=Path)
    args = parser.parse_args()
    try:
        if args.action == "init":
            init(args.file)
        else:
            print(summary(args.file))
    except FileExistsError:
        parser.error("文件已存在，请另选文件名")
    except (OSError, UnicodeError, csv.Error):
        parser.error("请检查文件权限和 UTF-8 CSV 格式")
    except ValueError as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
