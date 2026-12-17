#!/usr/bin/env python3
"""Тайминги замера i5 из тех же SRT: {"key","firstChunkMs","totalMs"} отдельным файлом.

ЗАЧЕМ (i5, 17.12). Ряд WER решает качество, но выбор small/medium — ещё и по цене:
латинская cold-start и p95 латентности мерить отдельно. Прибор Лабы берёт этот файл
(если он есть) и кладёт cold/p95 рядом с WER.

Что считается (и почему именно так):
- `firstChunkMs` — миллисекунды от начала записи до ПЕРВОЙ реплики: первый звук
  речи, который распознался. Не «время загрузки модели» (его отдельно видно в логе
  `[stt] done on whispercpp-cpu`), а именно задержка до первого текста — то, что
  слышит пользователь.
- `totalMs` — миллисекунды до конца последней реплики: полный объём распознанного.
Сумма по всем фразам даёт p95; первая фраза прогона — cold-start (её firstChunkMs).

Вход: та же папка SRT, что и у wer_replies.py (`<key>.srt`, ключи из phrases.json).

    python3 scripts/wer_timings.py --srt-dir <dir> [--phrases ...] --out <timings.jsonl>
"""
import argparse
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT_PHRASES = Path("/home/rudra/Projects/ability-lab/tools/voice-wer/phrases.json")
_TIME_LINE = re.compile(
    r"^(\d{2}):(\d{2}):(\d{2})[,.](\d{3})\s*-->\s*(\d{2}):(\d{2}):(\d{2})[,.](\d{3})"
)


def to_ms(h: str, m: str, s: str, ms: str) -> int:
    return ((int(h) * 60 + int(m)) * 60 + int(s)) * 1000 + int(ms)


def srt_first_last(path: Path) -> tuple[int, int] | None:
    """(ms to the first cue, ms to the end of the last cue), or None with no cues."""
    first: int | None = None
    last = 0
    for line in path.read_text(encoding="utf-8-sig").splitlines():
        found = _TIME_LINE.match(line.strip())
        if not found:
            continue
        start = to_ms(*found.group(1, 2, 3, 4))
        end = to_ms(*found.group(5, 6, 7, 8))
        if first is None:
            first = start
        last = max(last, end)
    if first is None:
        return None
    return first, last


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--srt-dir", type=Path, required=True)
    parser.add_argument("--phrases", type=Path, default=DEFAULT_PHRASES)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    phrases = json.loads(args.phrases.read_text(encoding="utf-8"))
    rows = []
    for phrase in phrases["фразы"]:
        path = args.srt_dir / f"{phrase['key']}.srt"
        timing = srt_first_last(path) if path.exists() else None
        if timing is None:
            rows.append({"key": phrase["key"], "firstChunkMs": None, "totalMs": None})
            continue
        first, last = timing
        rows.append({"key": phrase["key"], "firstChunkMs": first, "totalMs": last})
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with args.out.open("w", encoding="utf-8") as handle:
        for row in rows:
            handle.write(json.dumps(row, ensure_ascii=False) + "\n")
    present = sum(1 for r in rows if r["firstChunkMs"] is not None)
    print(f"wrote {present}/{len(rows)} timings to {args.out}")


if __name__ == "__main__":
    main()