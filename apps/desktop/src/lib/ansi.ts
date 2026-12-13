/**
 * Lightweight ANSI SGR color & control sequence tokenizer for the built-in PTY terminal (`M4-T09`).
 */

export interface AnsiSegment {
  text: string;
  className: string;
}

const CODE_TO_CLASS: Record<number, string> = {
  1: "ansi-bold",
  31: "ansi-fg-red",
  91: "ansi-fg-red",
  32: "ansi-fg-green",
  92: "ansi-fg-green",
  33: "ansi-fg-yellow",
  93: "ansi-fg-yellow",
  34: "ansi-fg-blue",
  94: "ansi-fg-blue",
  35: "ansi-fg-magenta",
  95: "ansi-fg-magenta",
  36: "ansi-fg-cyan",
  96: "ansi-fg-cyan",
  90: "ansi-fg-gray",
};

export function parseAnsiSegments(raw: string): AnsiSegment[] {
  // Strip cursor queries / OSC window title sequences while keeping SGR color codes (`\x1b[...m`).
  const cleaned = raw
    .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, "")
    .replace(/\x1b\[[0-9;?]*[A-HJKSTfnsu]/g, "")
    .replace(/\r\n/g, "\n");

  const segments: AnsiSegment[] = [];
  let activeClasses: string[] = [];
  const sgrRegex = /\x1b\[([0-9;]*)m/g;
  let lastIdx = 0;
  let match: RegExpExecArray | null;

  while ((match = sgrRegex.exec(cleaned)) !== null) {
    if (match.index > lastIdx) {
      segments.push({
        text: cleaned.slice(lastIdx, match.index),
        className: activeClasses.join(" "),
      });
    }
    const codes = (match[1] ?? "0")
      .split(";")
      .map((s) => Number.parseInt(s || "0", 10));
    for (const code of codes) {
      if (code === 0) {
        activeClasses = [];
      } else if (code === 22) {
        activeClasses = activeClasses.filter((c) => c !== "ansi-bold");
      } else if (code === 39) {
        activeClasses = activeClasses.filter((c) => !c.startsWith("ansi-fg-"));
      } else {
        const cls = CODE_TO_CLASS[code];
        if (cls) {
          if (cls.startsWith("ansi-fg-")) {
            activeClasses = activeClasses.filter((c) => !c.startsWith("ansi-fg-"));
          }
          if (!activeClasses.includes(cls)) {
            activeClasses.push(cls);
          }
        }
      }
    }
    lastIdx = sgrRegex.lastIndex;
  }

  if (lastIdx < cleaned.length) {
    segments.push({
      text: cleaned.slice(lastIdx),
      className: activeClasses.join(" "),
    });
  }

  return segments;
}
