// P1-4 — captions as phrases, not a stream of words.
//
// Whisper's transcript is a list of words with times and no punctuation at all, so a caption
// line reads "давай еще раз спустим звуком песен без звука". The words are right and the timing
// is right; what is missing is the shape of a sentence.
//
// This pass adds that shape WITHOUT touching a single timestamp: it re-writes only the text of
// each already-laid-out line. Lines, their start and their end are the ones the layout pass
// produced, so every word keeps the moment it had — the acceptance criterion for this work is
// "word times move by at most 50 ms", and the number here is zero by construction.
//
// Lines are read as a SEQUENCE, because a sentence usually spans two or three of them: a
// caption line breaks at a word count, not at a full stop. So a line gets a closing mark only
// where a sentence actually ends — at a real pause, or at the end of the film — and a line that
// continues a sentence is neither capitalised nor closed. Punctuating each line on its own was
// the first attempt, and it wrote "Welcome to OpenScreen the." in the middle of a sentence.
//
// Deliberately not a language model. A model that re-phrases text is a model that can drop a
// word, and a caption that says something the recording did not say is worse than a caption
// with a missing comma.

/** One laid-out caption line: text plus the span it is on screen for. */
export interface PunctuableLine {
	text: string;
	startSec: number;
	endSec: number;
}

/** A pause at least this long, between two lines, ends a sentence. Long enough to be a breath
 *  rather than the ordinary gap between words inside a phrase. */
export const SENTENCE_GAP_SEC = 0.45;

/** Words that open a question. Lower-case; the comparison is on the line's first word. */
const QUESTION_STARTERS = new Set([
	// Russian
	"кто",
	"что",
	"где",
	"когда",
	"почему",
	"зачем",
	"как",
	"какой",
	"какая",
	"какие",
	"сколько",
	"чей",
	"разве",
	"неужели",
	// English
	"who",
	"what",
	"where",
	"when",
	"why",
	"how",
	"which",
	"whose",
	"is",
	"are",
	"was",
	"were",
	"do",
	"does",
	"did",
	"can",
	"could",
	"would",
	"should",
	"will",
	"have",
	"has",
]);

/** Words that open an exclamation. Short on purpose: a wrong "!" reads as shouting. */
const EXCLAMATION_STARTERS = new Set(["ох", "ах", "ух", "wow", "oh", "hooray"]);

/** A sentence-closing mark, if the text already ends with one. */
const TERMINAL = /[.!?…]["'»”)]?$/;

function firstWord(text: string): string {
	const match = text.trim().match(/^[«"'„“(]*([^\s,.;:!?—–-]+)/);
	return match ? match[1].toLowerCase() : "";
}

function capitalise(text: string): string {
	// Leaves an opening quote or bracket where it is and lifts the letter after it.
	return text.replace(
		/^([«"'„“(]*)(\p{Ll})/u,
		(_whole, prefix: string, letter: string) => `${prefix}${letter.toUpperCase()}`,
	);
}

/**
 * One line's text with a closing mark, chosen by the sentence's own opening word.
 *
 * `sentenceOpener` says this line CONTINUES a sentence: it then closes the sentence without
 * being capitalised, because the capital belongs to the line the sentence began on.
 */
export function punctuateCaptionLine(text: string, sentenceOpener?: string): string {
	const trimmed = text.trim();
	if (!trimmed) return trimmed;
	const continuing = sentenceOpener !== undefined;
	// A comma or dash the transcript already carries at the line's end is not a full stop:
	// appending one after it produced "шуфтитрами,." in a live run.
	const shaped = (continuing ? trimmed : capitalise(trimmed)).replace(/[,;:—–-]+$/u, "").trimEnd();
	// Already punctuated: the transcript carried marks of its own, or this ran before.
	if (TERMINAL.test(shaped)) return shaped;
	const opener = sentenceOpener ?? firstWord(trimmed);
	const terminal = QUESTION_STARTERS.has(opener)
		? "?"
		: EXCLAMATION_STARTERS.has(opener)
			? "!"
			: ".";
	return `${shaped}${terminal}`;
}

/**
 * The same pass over laid-out lines, read as a sequence: a sentence starts where the previous
 * one closed, and closes at a pause of `SENTENCE_GAP_SEC` or more, or at the last line.
 * Returns lines with the same times they came in with.
 */
export function punctuateCaptionLines<T extends PunctuableLine>(
	lines: T[],
	options: { sentenceGapSec?: number } = {},
): T[] {
	const gap = options.sentenceGapSec ?? SENTENCE_GAP_SEC;
	const out: T[] = [];
	let sentenceOpener: string | null = null;
	for (let i = 0; i < lines.length; i++) {
		const line = lines[i];
		const startsSentence = sentenceOpener === null;
		if (startsSentence) sentenceOpener = firstWord(line.text);
		const next = lines[i + 1];
		const endsSentence = !next || next.startSec - line.endSec >= gap;
		let text = line.text.trim();
		if (startsSentence) text = capitalise(text);
		if (endsSentence) text = punctuateCaptionLine(text, sentenceOpener ?? undefined);
		if (endsSentence) sentenceOpener = null;
		out.push(text === line.text ? line : { ...line, text });
	}
	return out;
}
