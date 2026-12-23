import { formatBytes, formatRate, formatPercent, parseDurationSeconds, compareDurations } from "../formatting";
import { locale } from "../i18n";

describe("formatBytes (#166)", () => {
  it("uses >= boundaries: 1023 B, 1024 -> 1.0 KB, 1 MiB -> 1.0 MB, 1 GiB -> 1.0 GB", () => {
    expect(formatBytes(0)).toBe("0 B");
    expect(formatBytes(1023)).toBe("1023 B");
    expect(formatBytes(1024)).toBe("1.0 KB");
    expect(formatBytes(1_048_576)).toBe("1.0 MB");
    expect(formatBytes(1_073_741_824)).toBe("1.0 GB");
  });

  it("guards non-finite and negative input", () => {
    expect(formatBytes(Number.NaN)).toBe("0 B");
    expect(formatBytes(-5)).toBe("0 B");
    expect(formatBytes(Number.POSITIVE_INFINITY)).toBe("0 B");
  });
});

describe("formatRate (#166)", () => {
  it("reaches GB/s instead of overflowing MB/s", () => {
    expect(formatRate(512)).toBe("512 B/s");
    expect(formatRate(1024)).toBe("1.0 KB/s");
    expect(formatRate(1_048_576)).toBe("1.0 MB/s");
    expect(formatRate(1_073_741_824)).toBe("1.0 GB/s");
  });
});

describe("formatPercent (#166)", () => {
  afterEach(() => {
    locale.set("en");
  });

  it("uses the UI locale decimal separator (comma in es)", () => {
    locale.set("en");
    expect(formatPercent(12.34, 1)).toBe("12.3%");
    locale.set("es");
    expect(formatPercent(12.34, 1)).toBe("12,3%");
    expect(formatBytes(1536)).toBe("1,5 KB");
    expect(formatRate(1536)).toBe("1,5 KB/s");
  });

  it("never adds a thousands separator", () => {
    expect(formatPercent(1234.5)).toBe("1234.5%");
    expect(formatBytes(1023 * 1024)).toBe("1023.0 KB");
  });
});

describe("parseDurationSeconds / compareDurations (#166)", () => {
  it("parses single, compound and clock durations", () => {
    expect(parseDurationSeconds("90s")).toBe(90);
    expect(parseDurationSeconds("3h 15m")).toBe(3 * 3600 + 15 * 60);
    expect(parseDurationSeconds("1:30:00")).toBe(5400);
    expect(parseDurationSeconds("2m")).toBe(120);
  });

  it("rejects non-durations", () => {
    expect(parseDurationSeconds("Chrome")).toBeNull();
    expect(parseDurationSeconds("3x")).toBeNull();
    expect(parseDurationSeconds("")).toBeNull();
  });

  it("orders uptimes by real length, not lexicographically", () => {
    const sorted = ["10m", "9m", "1h", "59m", "3h 15m"].sort(compareDurations);
    expect(sorted).toEqual(["9m", "10m", "59m", "1h", "3h 15m"]);
  });
});
