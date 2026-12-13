/**
 * Jooy preview runtime injection script (`/__jooy/inject.js`).
 * Captures client errors, builds compact DOM snapshots, locates `data-jooy-loc` source nodes,
 * and powers the Studio Visual Component Picker with local crop thumbnail generation (`M1-T09b` / `M4-T06`).
 */

export interface ParsedSourceLocation {
  file: string;
  line: number;
  column: number;
}

export interface JooyElementSelection {
  tagName: string;
  sourceLocation: string | null;
  parsedLocation: ParsedSourceLocation;
  textPreview: string;
  rect: { x: number; y: number; width: number; height: number };
  cropDataUrl: string;
}

export function parseSourceLocation(raw: string | null | undefined): ParsedSourceLocation {
  if (!raw || !raw.trim()) {
    return { file: "index.html", line: 1, column: 1 };
  }
  // Supports `src/components/Button.tsx:18:5` as well as Windows paths `src\App.tsx:12:3`.
  const match = /^(.*):(\d+):(\d+)$/.exec(raw.trim());
  if (match?.[1] && match[2] && match[3]) {
    return {
      file: match[1].replace(/\\/g, "/"),
      line: Math.max(1, Number.parseInt(match[2], 10) || 1),
      column: Math.max(1, Number.parseInt(match[3], 10) || 1),
    };
  }
  const twoPart = /^(.*):(\d+)$/.exec(raw.trim());
  if (twoPart?.[1] && twoPart[2]) {
    return {
      file: twoPart[1].replace(/\\/g, "/"),
      line: Math.max(1, Number.parseInt(twoPart[2], 10) || 1),
      column: 1,
    };
  }
  return { file: raw.trim().replace(/\\/g, "/"), line: 1, column: 1 };
}

function escapeXml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

/**
 * Generates a self-contained SVG data-URL crop preview card of a selected DOM component
 * (zero cross-origin canvas taint, works identically across WKWebView / WebView2 / WebKitGTK).
 */
export function buildElementCropDataUrl(opts: {
  tagName: string;
  file: string;
  line: number;
  textPreview: string;
  width: number;
  height: number;
  bgColor?: string;
  fgColor?: string;
}): string {
  const bg = opts.bgColor && opts.bgColor !== "rgba(0, 0, 0, 0)" ? opts.bgColor : "#1e293b";
  const fg = opts.fgColor || "#f8fafc";
  const label = escapeXml(`<${opts.tagName}> ${opts.file}:${opts.line}`);
  const snippet = escapeXml((opts.textPreview || opts.tagName).slice(0, 44));
  const dims = escapeXml(`${Math.round(opts.width)}×${Math.round(opts.height)}px`);
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="240" height="84" viewBox="0 0 240 84">
    <rect width="240" height="84" rx="8" fill="#0f172a" stroke="#6366f1" stroke-width="2"/>
    <rect x="10" y="10" width="220" height="42" rx="5" fill="${escapeXml(bg)}" stroke="#334155"/>
    <text x="18" y="36" fill="${escapeXml(fg)}" font-family="ui-sans-serif,system-ui,sans-serif" font-size="13" font-weight="600">${snippet}</text>
    <text x="12" y="71" fill="#a5b4fc" font-family="ui-monospace,monospace" font-size="10">${label}</text>
    <text x="228" y="71" text-anchor="end" fill="#94a3b8" font-family="ui-monospace,monospace" font-size="10">${dims}</text>
  </svg>`;
  return `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`;
}

export function locateComponentAtPoint(x: number, y: number): JooyElementSelection | null {
  const el = document.elementFromPoint(x, y);
  if (!el) return null;
  const locCarrier = el.closest("[data-jooy-loc]");
  const sourceLocation = locCarrier ? locCarrier.getAttribute("data-jooy-loc") : null;
  const parsedLocation = parseSourceLocation(sourceLocation);
  const r = el.getBoundingClientRect();
  const tagName = el.tagName.toLowerCase();
  const textPreview = (el.textContent ?? "").trim().slice(0, 120);
  const computed = typeof window.getComputedStyle === "function" ? window.getComputedStyle(el) : null;
  const cropDataUrl = buildElementCropDataUrl({
    tagName,
    file: parsedLocation.file,
    line: parsedLocation.line,
    textPreview,
    width: r.width,
    height: r.height,
    bgColor: computed?.backgroundColor,
    fgColor: computed?.color,
  });
  return {
    tagName,
    sourceLocation,
    parsedLocation,
    textPreview,
    rect: { x: r.x, y: r.y, width: r.width, height: r.height },
    cropDataUrl,
  };
}

export function buildCompactDomSnapshot(root: Element = document.body, maxDepth = 5): string {
  const lines: string[] = [];
  function walk(node: Element, depth: number): void {
    if (depth > maxDepth) return;
    const indent = "  ".repeat(depth);
    const role = node.getAttribute("role") ?? node.tagName.toLowerCase();
    const loc = node.getAttribute("data-jooy-loc");
    const label =
      node.getAttribute("aria-label") ??
      (node.children.length === 0 ? (node.textContent ?? "").trim().slice(0, 60) : "");
    const locSuffix = loc ? ` @${loc}` : "";
    const labelSuffix = label ? ` "${label}"` : "";
    lines.push(`${indent}- ${role}${locSuffix}${labelSuffix}`);
    for (let i = 0; i < node.children.length; i += 1) {
      const child = node.children[i];
      if (child) walk(child, depth + 1);
    }
  }
  walk(root, 0);
  return lines.join("\n");
}
