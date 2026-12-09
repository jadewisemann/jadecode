#!/usr/bin/env python3
"""jc-bench 결과(JSON 줄)를 기준선과 비교한다. 기준 G5.

사용: tools/bench-compare.py <기준선.jsonl> <이번.jsonl> [--tolerance 0.2]
지표마다 '낮을수록 좋음'이다. 기준선 × (1 + 허용 폭)을 넘으면 종료 코드 1.
같은 기계에서 잰 기준선끼리만 비교한다(절대 시간은 기계마다 다르다).
"""
import json
import sys


def key(row):
    b = row.get("bench")
    if b == "append":
        return f"append[batch={row['batch']},fsync={row['fsync']}].ms_per_event", row["ms_per_event"]
    if b == "rebuild":
        return "rebuild.cold_ms", row["cold_ms"]
    if b == "subscribe":
        return "subscribe.per_sub_us_p50", row["per_sub_us_p50"]
    if b == "client":
        return "client.event_apply_us", row["event_apply_us"]
    if b == "check":
        return "check.ms", row["ms"]
    return None


def load(path):
    out = {}
    with open(path) as f:
        for line in f:
            line = line.strip()
            if not line.startswith("{"):
                continue
            k = key(json.loads(line))
            if k:
                out[k[0]] = float(k[1])
    return out


def main():
    args = sys.argv[1:]
    tol = 0.2
    if "--tolerance" in args:
        i = args.index("--tolerance")
        tol = float(args[i + 1])
        del args[i : i + 2]
    base, cur = load(args[0]), load(args[1])
    bad = 0
    print(f"{'지표':48} {'기준선':>10} {'이번':>10} {'변화':>8}")
    for k in sorted(base):
        if k not in cur:
            print(f"{k:48} {base[k]:>10.3f} {'없음':>10}")
            bad += 1
            continue
        # 아주 작은 값(1µs 아래)은 잡음이 커서 절대 여유를 둔다.
        limit = max(base[k] * (1 + tol), base[k] + 0.05)
        change = (cur[k] / base[k] - 1) * 100 if base[k] else 0.0
        mark = "  초과" if cur[k] > limit else ""
        print(f"{k:48} {base[k]:>10.3f} {cur[k]:>10.3f} {change:>+7.1f}%{mark}")
        if cur[k] > limit:
            bad += 1
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
