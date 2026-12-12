/**
 * Jooy preview runtime injection script (`/__jooy/inject.js`).
 * Captures client errors, builds compact DOM snapshots, and locates `data-jooy-loc` source nodes.
 */

export interface JooyElementSelection {
  tagName: string;
  sourceLocation: string | null;
  textPreview: string;
  rect: { x: number; y: number; width: number; height: number };
}

export function locateComponentAtPoint(x: number, y: number): JooyElementSelection | null {
  const el = document.elementFromPoint(x, y);
  if (!el) return null;
  const locCarrier = el.closest("[data-jooy-loc]");
  const sourceLocation = locCarrier ? locCarrier.getAttribute("data-jooy-loc") : null;
  const r = el.getBoundingClientRect();
  return {
    tagName: el.tagName.toLowerCase(),
    sourceLocation,
    textPreview: (el.textContent ?? "").trim().slice(0, 120),
    rect: { x: r.x, y: r.y, width: r.width, height: r.height },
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
