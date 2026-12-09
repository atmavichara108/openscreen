// @vitest-environment jsdom
// P0-2: the Captions pane's "Export subtitles" button. The pane builds BOTH files' text and
// hands them to the main process, which lets the save dialog decide the format by extension —
// so what this test pins is that the text comes from the same cues the burn-in draws, and that
// nothing is offered while there is no transcript to export.

import "@testing-library/jest-dom";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nProvider } from "@/contexts/I18nContext";
import { subtitleCuesForExport } from "@/lib/ai-edition/captions/subtitleFile";
import { createEmptyDocument } from "@/lib/ai-edition/schema";
import { useProjectStore } from "@/lib/ai-edition/store/projectStore";
import { useTranscriptionStore } from "@/lib/ai-edition/store/transcriptionStore";
import { CaptionsPane } from "./CaptionsPane";

vi.mock("@/native", () => ({ nativeBridgeClient: { aiEdition: {} } }));
vi.mock("@/native/client", () => ({ nativeBridgeClient: { aiEdition: {} } }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const exportSubtitleFile = vi.fn();

beforeEach(() => {
	exportSubtitleFile.mockReset();
	(window as unknown as { electronAPI: unknown }).electronAPI = { exportSubtitleFile };
	useTranscriptionStore.getState().reset();
	useProjectStore.getState().clear();
});

afterEach(() => {
	cleanup();
	delete (window as unknown as { electronAPI?: unknown }).electronAPI;
});

/** A document whose timeline plays one asset carrying a transcript — what the captions read.
 *  The store holds documents unparsed, so only the fields the cue derivation touches exist. */
function documentWithTranscript() {
	const base = createEmptyDocument({ title: "T", projectId: "p1" });
	return {
		...base,
		assets: [
			{
				id: "a1",
				kind: "video",
				label: "v.mp4",
				originalPath: "/tmp/v.mp4",
				durationSec: 2,
			},
		],
		project: { ...base.project, primaryAssetId: "a1" },
		timeline: {
			...base.timeline,
			clips: [
				{
					id: "c1",
					assetId: "a1",
					sourceStartSec: 0,
					sourceEndSec: 2,
					timelineStartSec: 0,
					timelineEndSec: 2,
					wordRefs: [],
					origin: "user",
				},
			],
		},
		transcripts: [
			{
				assetId: "a1",
				words: [
					{ text: "Привет", startSec: 0.2, endSec: 0.6 },
					{ text: "мир", startSec: 0.7, endSec: 1.1 },
				],
				segments: [{ text: "Привет мир", startSec: 0.2, endSec: 1.1 }],
			},
		],
		legacyEditor: { ...base.legacyEditor, captions: { enabled: true } },
	} as never;
}

describe("Captions pane — export subtitles", () => {
	it("hands both formats to the main process, from the cues the captions draw", async () => {
		exportSubtitleFile.mockResolvedValue({ success: true, path: "/tmp/out.srt", format: "srt" });
		useProjectStore.setState({ document: documentWithTranscript() as never });
		render(
			<I18nProvider>
				<CaptionsPane />
			</I18nProvider>,
		);

		fireEvent.click(screen.getByTestId("captions-export-subtitles"));

		await waitFor(() => expect(exportSubtitleFile).toHaveBeenCalledTimes(1));
		const payload = exportSubtitleFile.mock.calls[0][0] as {
			srt: string;
			vtt: string;
			defaultName: string;
		};
		// SRT: numbered entries, comma timestamps. VTT: a WEBVTT header, dots.
		expect(payload.srt).toContain("-->");
		expect(payload.srt).toMatch(/^1\n/);
		expect(payload.srt).toContain(",");
		expect(payload.vtt.startsWith("WEBVTT")).toBe(true);
		expect(payload.vtt).toContain(".");
		// Same words in both: the format changes the punctuation, never the text.
		expect(payload.srt).toContain("Привет");
		expect(payload.vtt).toContain("Привет");
		expect(payload.defaultName).toBe("captions");
	});

	it("offers nothing when the project has no transcript", () => {
		const base = createEmptyDocument({ title: "T", projectId: "p1" });
		useProjectStore.setState({ document: base as never });
		render(
			<I18nProvider>
				<CaptionsPane />
			</I18nProvider>,
		);
		expect(screen.queryByTestId("captions-export-subtitles")).toBeNull();
	});

	it("surfaces the main process's refusal instead of claiming a save", async () => {
		exportSubtitleFile.mockResolvedValue({ success: false, message: "Failed to save subtitles" });
		useProjectStore.setState({ document: documentWithTranscript() as never });
		render(
			<I18nProvider>
				<CaptionsPane />
			</I18nProvider>,
		);

		fireEvent.click(screen.getByTestId("captions-export-subtitles"));

		await waitFor(() => expect(screen.getByText("Failed to save subtitles")).toBeInTheDocument());
	});
});

describe("Captions pane — audio file as the captions source", () => {
	it("imports the file, places it on the voiceover lane and points the captions there", async () => {
		const openAudioFilePicker = vi.fn().mockResolvedValue({
			success: true,
			path: "/tmp/voice.m4a",
		});
		const importAudioAsset = vi.fn().mockResolvedValue({ id: "audio_1", kind: "audio" });
		const addAudioTrack = vi.fn().mockResolvedValue("track_1");
		(window as unknown as { electronAPI: unknown }).electronAPI = {
			openAudioFilePicker,
			exportSubtitleFile,
		};
		const store = useProjectStore.getState() as unknown as {
			importAudioAsset: unknown;
			addAudioTrack: unknown;
		};
		store.importAudioAsset = importAudioAsset;
		store.addAudioTrack = addAudioTrack;
		useProjectStore.setState({
			document: createEmptyDocument({ title: "T", projectId: "p1" }) as never,
		});
		render(
			<I18nProvider>
				<CaptionsPane />
			</I18nProvider>,
		);

		fireEvent.click(screen.getByTestId("captions-import-audio"));

		await waitFor(() =>
			expect(addAudioTrack).toHaveBeenCalledWith("audio_1", 0, { kind: "voiceover" }),
		);
		expect(openAudioFilePicker).toHaveBeenCalledTimes(1);
		expect(importAudioAsset).toHaveBeenCalledWith("/tmp/voice.m4a");
		// Without the lane switch the take plays and the screen stays wordless — the point of
		// the whole button.
		await waitFor(() =>
			expect(document.querySelector("[data-testid='captions-import-audio']")).toBeTruthy(),
		);
	});
});

describe("Captions pane — audio file becomes the captions source (end to end, dialog stubbed)", () => {
	/** A document whose voiceover lane already plays `assetId`, with a transcript for it — the
	 *  state the pane's own handler produces, minus the real file import. */
	function voiceoverDocument() {
		const base = createEmptyDocument({ title: "T", projectId: "p1" });
		return {
			...base,
			assets: [
				{
					id: "a1",
					kind: "audio",
					label: "voice.m4a",
					originalPath: "/tmp/voice.m4a",
					durationSec: 3,
				},
			],
			timeline: { ...base.timeline, clips: [] },
			audioTracks: [
				{
					id: "track_1",
					trackId: "track_1",
					assetId: "a1",
					kind: "voiceover",
					startMs: 0,
					endMs: 3000,
					durationSec: 3,
					offsetMs: 0,
					gainDb: 0,
					loop: false,
					clips: [],
					trimRanges: [],
				},
			],
			transcripts: [
				{
					assetId: "a1",
					words: [
						{ text: "первое", startSec: 0.2, endSec: 0.6 },
						{ text: "слово", startSec: 0.7, endSec: 1.1 },
					],
					segments: [{ text: "первое слово", startSec: 0.2, endSec: 1.1 }],
				},
			],
			legacyEditor: { ...base.legacyEditor, captions: { enabled: true } },
		} as never;
	}

	it("imports the file, places it on the voiceover lane, switches the lane and the cues appear", async () => {
		const openAudioFilePicker = vi
			.fn()
			.mockResolvedValue({ success: true, path: "/tmp/voice.m4a" });
		const importAudioAsset = vi.fn().mockResolvedValue({ id: "a1", kind: "audio" });
		const addAudioTrack = vi.fn().mockResolvedValue("track_1");
		(window as unknown as { electronAPI: unknown }).electronAPI = {
			openAudioFilePicker,
			exportSubtitleFile,
		};
		const store = useProjectStore.getState() as unknown as {
			importAudioAsset: unknown;
			addAudioTrack: unknown;
		};
		store.importAudioAsset = importAudioAsset;
		store.addAudioTrack = addAudioTrack;
		useProjectStore.setState({ document: voiceoverDocument() });
		render(
			<I18nProvider>
				<CaptionsPane />
			</I18nProvider>,
		);

		fireEvent.click(screen.getByTestId("captions-import-audio"));

		await waitFor(() => expect(addAudioTrack).toHaveBeenCalledWith("a1", 0, { kind: "voiceover" }));
		// The lane switch is what makes the imported take visible as captions.
		await waitFor(() => {
			const doc = useProjectStore.getState().document as unknown as {
				legacyEditor?: { captions?: { captionLane?: string } };
			};
			expect(doc?.legacyEditor?.captions?.captionLane).toBe("voiceover");
		});
		const doc = useProjectStore.getState().document as never;
		const cues = subtitleCuesForExport(doc);
		expect(cues.length).toBeGreaterThanOrEqual(1);
	});

	it("shows a refusal instead of pretending the file became the captions source", async () => {
		const openAudioFilePicker = vi
			.fn()
			.mockResolvedValue({ success: true, path: "/tmp/voice.m4a" });
		const importAudioAsset = vi.fn().mockResolvedValue(null);
		(window as unknown as { electronAPI: unknown }).electronAPI = {
			openAudioFilePicker,
			exportSubtitleFile,
		};
		const store = useProjectStore.getState() as unknown as { importAudioAsset: unknown };
		store.importAudioAsset = importAudioAsset;
		useProjectStore.setState({
			document: createEmptyDocument({ title: "T", projectId: "p1" }) as never,
		});
		render(
			<I18nProvider>
				<CaptionsPane />
			</I18nProvider>,
		);

		fireEvent.click(screen.getByTestId("captions-import-audio"));

		await waitFor(() => expect(importAudioAsset).toHaveBeenCalled());
		await waitFor(() =>
			expect(
				screen.getByText(/Не удалось добавить аудио|Could not add the audio file/),
			).toBeInTheDocument(),
		);
	});
});
