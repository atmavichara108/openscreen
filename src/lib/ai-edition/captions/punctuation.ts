// P1-4 — captions as phrases, not a stream of words.
//
// Whisper's transcript is a list of words with times and no punctuation at all, so a caption
// line today reads "давай еще раз спустим звуком песен без звука". The words are right and
// the timing is right; what is missing is the shape of a sentence.
//
// This pass adds that shape WITHOUT touching a single timestamp: it re-writes only the text of
// each already-laid-out line. Lines, their start and their end are the ones the layout pass
// produced, so every word keeps the moment it had — the acceptance criterion for this work is
// "word times move by at most 50 ms", and the number here is zero by construction.
//
// Deliberately not a language model. A model that re-phrases text is a model that can drop a
// word, and a caption that says something the recording did not say is worse than a caption
// with a missing comma. The rules are the ones a reader expects:
//
//   - a line starts with a capital;
//   - a line ends with a full stop, a question mark when it opens like a question, or an
//     exclamation mark when it opens like an exclamation;
//   - commas go in front of a short, closed list of conjunctions, and nowhere else.
//
// Everything it does is idempotent: text that already carries its own punctuation is left
// alone, so running it over an already-punctuated transcript (or over a translation layer that
// came punctuated) changes nothing.

/** Words that open a question. Lower-case; the comparison is on the capitalised form. */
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
	"можно",
	"стоит",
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
const EXCLAMATION_STARTERS = new Set(["о", "ох", "ах", "ух", "ну", "wow", "oh", "hooray"]);

/** Conjunctions a comma belongs in front of, per language. Nothing else gets one. */
const COMMA_BEFORE = new Set([
	// Russian: "а", "но", "что", "чтобы", "потому", "если", "когда", "который", "где"
	"а",
	"но",
	"что",
	"чтобы",
	"потому",
	"если",
	"когда",
	"который",
	"которая",
	"которые",
	"где",
	"хотя",
	"зато",
	"или",
	// English
	"but",
	"and",
	"because",
	"so",
	"which",
	"while",
]);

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

/** One line's text with its shape restored. Timestamps never enter this function. */
export function punctuateCaptionLine(text: string): string {
	const trimmed = text.trim();
	if (!trimmed) return trimmed;
	const opener = firstWord(trimmed);
	const capitalised = capitalise(trimmed);
	// Already punctuated: the transcript carried marks of its own, or this ran before.
	if (TERMINAL.test(capitalised)) return capitalised;

	const terminal = QUESTION_STARTERS.has(opener)
		? "?"
		: EXCLAMATION_STARTERS.has(opener)
			? "!"
			: ".";
	const withCommas = capitalised.replace(/\s+([^\s,.;:!?—–-]+)/g, (match, word: string) =>
		COMMA_BEFORE.has(word.toLowerCase()) ? `, ${word}` : match,
	);
	return `${withCommas}${terminal}`;
}

/** The same pass over laid-out lines: text only, start and end untouched. */
export function punctuateCaptionLines<T extends { text: string }>(lines: T[]): T[] {
	return lines.map((line) => {
		const text = punctuateCaptionLine(line.text);
		return text === line.text ? line : { ...line, text };
	});
}
