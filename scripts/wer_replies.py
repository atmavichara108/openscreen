#!/usr/bin/env python3
"""Собрать JSONL реплик для wer_from_texts.py из SRT, которые пишет `captions --srt`.

ЗАЧЕМ (i5, 17.12). Выбор small/medium должен мериться движком ПРОДУКТА (GGML через
whisper-stt-server), а не faster-whisper из прибора Лабы. Мы гоним `openscreen captions
--model small|medium` по 21 записи эталона, снимаем получившиеся SRT и сводим их в
один файл, который её wer_from_texts.py считает против phrases.json.

Формат вывода — по строке на запись эталона:

    {"key":"l01","text":"привет доктор сегодня проверим голосовой ввод"}

Нормализацию и Leyenshtein делает прибор; здесь только склейка реплик одного SRT в
одну строку и жёсткая сверка ключей с эталоном (21 фраза, l01…l21). Сверка нужна,
чтобы опечатка в имени файла не превратилась в «WER вырос» — это тот же класс,
что ложный FAIL от моргания экрана.

    python3 scripts/wer_replies.py --srt-dir <dir> [--phrases <path>] --out <replies.jsonl>
    python3 scripts/wer_replies.py --srt <one.srt> --key l07 --out <replies.jsonl>
"""
import argparse
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT_PHRASES = Path(
    "/home/rudra/Projects/ability-lab/tools/voice-wer/phrases.json"
)
_CUE_INDEX = re.compile(r"^\s*(\d+)\s*$")
_TIMING = re.compile(r"-->")


def srt_text(path: Path) -> str:
    """Plain text of one SRT: cue numbers/timings out, cue lines joined in order."""
    lines: list[str] = []
    for raw in path.read_text(encoding="utf-8-sig").splitlines():
        line = raw.strip()
        if not line or _CUE_INDEX.match(line) or _TIMING.search(line):
            continue
        lines.append(line)
    # The caption renderer may break a phrase into several cues; the reference text is
    # one phrase, so the recognised words of every cue belong to the same answer.
    return " ".join(lines).strip()


def expected_keys(phrases: Path) -> list[str]:
    data = json.loads(phrases.read_text(encoding="utf-8"))
    return [p["key"] for p in data["фразы"]]


def collect(srt_dir: Path | None, srt: Path | None, key: str | None, keys: list[str]) -> dict[str, str]:
    answers: dict[str, str] = {}
    if srt is not None:
        if not key:
            raise SystemExit("--srt requires --key (which phrase it recognises)")
        if key not in keys:
            raise SystemExit(f"--key {key} is not a key in the reference set")
        answers[key] = srt_text(srt)
        return answers
    if srt_dir is None:
        raise SystemExit("give --srt-dir or --srt")
    files = sorted(srt_dir.glob("*.srt"))
    stems = {p.stem.lower(): p for p in files}
    for wanted in keys:
        found = stems.get(wanted.lower()) or stems.get(wanted.lower().removeprefix("l").zfill(2))
        if found is None:
            # A bare index (1.srt … 21.srt) is also accepted: some exporters name by
            # order rather than by the phrase key.
            index = wanted.removeprefix("l")
            found = stems.get(index) or stems.get(index.zfill(2)) or stems.get(index.zfill(3))
        if found is None:
            raise SystemExit(
                f"no SRT for {wanted} in {srt_dir}; expected files named {wanted}.srt or its index"
            )
        answers[wanted] = srt_text(found)
    return answers


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--srt-dir", type=Path)
    parser.add_argument("--srt", type=Path)
    parser.add_argument("--key")
    parser.add_argument("--phrases", type=Path, default=DEFAULT_PHRASES)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    keys = expected_keys(args.phrases)
    answers = collect(args.srt_dir, args.srt, args.key, keys)
    lines = [json.dumps({"key": k, "text": answers[k]}, ensure_ascii=False) for k in keys]
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"wrote {len(lines)} replies to {args.out}")


if __name__ == "__main__":
    main()
