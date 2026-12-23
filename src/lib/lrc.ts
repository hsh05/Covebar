// Synced lyrics in the LRC format: "[01:23.45] a line".

export interface LyricLine {
  /** Seconds into the track. */
  at: number;
  text: string;
}

export function parseLrc(raw: string): LyricLine[] {
  const out: LyricLine[] = [];
  for (const line of raw.split("\n")) {
    const text = line.replace(/\[[^\]]*\]/g, "").trim();
    // One line can carry several times when it repeats.
    for (const m of line.matchAll(/\[(\d+):(\d+(?:\.\d+)?)\]/g)) out.push({ at: +m[1] * 60 + +m[2], text });
  }
  return out.sort((a, b) => a.at - b.at);
}

/** The line being sung at `seconds`: "" before the first one, a note during instrumental parts. */
export function lineAt(lines: LyricLine[], seconds: number): string {
  let hit: LyricLine | undefined;
  for (const l of lines) {
    if (l.at > seconds + 0.25) break;
    hit = l;
  }
  return hit ? hit.text || "♪" : "";
}
