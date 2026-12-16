// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

import { toast } from "sonner";
import { canTurnMicrophoneOn, shouldRecordMicrophone } from "./microphoneAvailability";

/** A device list as Chromium answers it: only `kind` is read. */
const withInputs = (inputs: number) => ({
	enumerateDevices: vi
		.fn()
		.mockResolvedValue(
			Array.from({ length: inputs }, () => ({ kind: "audioinput", deviceId: "d", label: "" })),
		),
});

/** What `forgetMicrophone` reaches for: the main process stores the flag and republishes. */
const prefs = () => {
	const spy = vi.fn().mockResolvedValue({ micEnabled: false });
	Object.defineProperty(window, "electronAPI", {
		configurable: true,
		value: { setRecordingPrefs: spy },
	});
	return spy;
};

describe("microphoneAvailability — the microphone the OS does or does not list", () => {
	beforeEach(() => {
		vi.mocked(toast.error).mockClear();
	});

	afterEach(() => {
		Reflect.deleteProperty(window, "electronAPI");
		Reflect.deleteProperty(navigator, "mediaDevices");
	});

	it("records the microphone when one is listed, without touching the stored pref", async () => {
		const set = prefs();
		Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: withInputs(1) });
		await expect(shouldRecordMicrophone(true)).resolves.toBe(true);
		expect(set).not.toHaveBeenCalled();
	});

	it("still records when the microphone is switched off by the user", async () => {
		const set = prefs();
		Object.defineProperty(navigator, "mediaDevices", {
			configurable: true,
			value: { enumerateDevices: vi.fn() },
		});
		await expect(shouldRecordMicrophone(false)).resolves.toBe(false);
		expect(set).not.toHaveBeenCalled();
	});

	it("clears a stored on when no input is listed, and says so", async () => {
		const set = prefs();
		Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: withInputs(0) });
		await expect(shouldRecordMicrophone(true)).resolves.toBe(false);
		expect(set).toHaveBeenCalledWith({ micEnabled: false });
	});

	it("a failed enumeration is not 'no microphone' (#995)", async () => {
		const set = prefs();
		Object.defineProperty(navigator, "mediaDevices", {
			configurable: true,
			value: { enumerateDevices: vi.fn().mockRejectedValue(new Error("no mediaDevices")) },
		});
		await expect(shouldRecordMicrophone(true)).resolves.toBe(true);
		expect(set).not.toHaveBeenCalled();
	});

	it("canTurnMicrophoneOn refuses with one toast and clears the stored on", async () => {
		const set = prefs();
		Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: withInputs(0) });
		const t = (key: string) => key;
		await expect(canTurnMicrophoneOn(t)).resolves.toBe(false);
		expect(toast.error).toHaveBeenCalledTimes(1);
		expect(toast.error).toHaveBeenCalledWith("rec.noMicrophoneFound");
		expect(set).toHaveBeenCalledWith({ micEnabled: false });
	});

	it("a second caller while a check is pending shares its answer and its one toast", async () => {
		const set = prefs();
		Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: withInputs(0) });
		const t = (key: string) => key;
		const [first, second] = await Promise.all([canTurnMicrophoneOn(t), canTurnMicrophoneOn(t)]);
		expect([first, second]).toEqual([false, false]);
		expect(toast.error).toHaveBeenCalledTimes(1);
		expect(set).toHaveBeenCalledTimes(1);
	});
});
