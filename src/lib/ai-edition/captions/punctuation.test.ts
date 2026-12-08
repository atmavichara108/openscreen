import { describe, expect, it } from "vitest";
import { punctuateCaptionLine, punctuateCaptionLines } from "./punctuation";

describe("punctuateCaptionLine", () => {
	it("gives a line the shape of a sentence", () => {
		expect(punctuateCaptionLine("давай еще раз спустим звуком")).toBe(
			"Давай еще раз спустим звуком.",
		);
		expect(punctuateCaptionLine("hello there friend")).toBe("Hello there friend.");
	});

	it("asks a question when the line opens like one", () => {
		expect(punctuateCaptionLine("что это было")).toBe("Что это было?");
		expect(punctuateCaptionLine("what was that")).toBe("What was that?");
	});

	it("leaves text that already carries its own punctuation alone", () => {
		// A punctuated transcript (or a translation layer that came punctuated) must survive
		// the pass unchanged: running it twice is the same as running it once.
		expect(punctuateCaptionLine("Привет, мир.")).toBe("Привет, мир.");
		expect(punctuateCaptionLine("Что это?")).toBe("Что это?");
		expect(punctuateCaptionLine(punctuateCaptionLine("давай еще раз"))).toBe("Давай еще раз.");
	});

	it("does not stack a full stop on a comma the transcript already had", () => {
		// Seen in a live run: "доделать работу над шуфтитрами,." — the word ended with a comma
		// and the closing mark was appended after it.
		expect(punctuateCaptionLine("доделать работу над шуфтитрами,")).toBe(
			"Доделать работу над шуфтитрами.",
		);
	});

	it("ignores an empty line instead of writing a lone full stop", () => {
		expect(punctuateCaptionLine("   ")).toBe("");
	});

	it("keeps an opening quote outside the capital", () => {
		expect(punctuateCaptionLine("«давай»")).toBe("«Давай».");
	});
});

describe("punctuateCaptionLines", () => {
	it("changes text only: the line's times are the ones the layout produced", () => {
		const lines = [
			{ startSec: 0.5, endSec: 1.25, text: "давай еще раз" },
			{ startSec: 2, endSec: 3.5, text: "что это было" },
		];
		const out = punctuateCaptionLines(lines);
		expect(out.map((l) => [l.startSec, l.endSec])).toEqual([
			[0.5, 1.25],
			[2, 3.5],
		]);
		expect(out.map((l) => l.text)).toEqual(["Давай еще раз.", "Что это было?"]);
	});

	it("keeps a sentence whole when the layout breaks it across two lines", () => {
		// The line break is a word count, not a full stop: closing the first line here is how
		// the first version wrote "Welcome to OpenScreen the." in the middle of a sentence.
		const lines = [
			{ startSec: 0, endSec: 1.2, text: "welcome to openscreen the" },
			{ startSec: 1.25, endSec: 2.4, text: "screen capture app" },
		];
		const out = punctuateCaptionLines(lines);
		expect(out.map((l) => l.text)).toEqual(["Welcome to openscreen the", "screen capture app."]);
	});

	it("closes a sentence at the pause, and asks the question with the sentence's opener", () => {
		const lines = [
			{ startSec: 0, endSec: 1, text: "что это было" },
			{ startSec: 1.05, endSec: 2, text: "и почему так" },
			{ startSec: 3, endSec: 4, text: "ладно" },
		];
		const out = punctuateCaptionLines(lines);
		// The question spans two lines: only its closing line carries the mark, and the mark is
		// the one its opening word asked for.
		expect(out.map((l) => l.text)).toEqual(["Что это было", "и почему так?", "Ладно."]);
	});
});
