<script lang="ts">
  // The TunePeek add-on's flyout. The backend sends the player's state about twice a second
  // while it is open; this window never has keyboard focus.
  import { listen } from "@tauri-apps/api/event";
  import { invoke } from "@tauri-apps/api/core";
  import { fade } from "svelte/transition";
  import Icon from "../lib/Icon.svelte";
  import { mmss } from "../lib/format";
  import { lineAt, parseLrc, type LyricLine } from "../lib/lrc";
  import { store } from "../lib/settings.svelte";
  import type { PeekTrack } from "../lib/types";
  import { speakerIcon } from "../widgets/volume/VolumeTile.svelte";

  const cfg = $derived(store.s!.tunePeek);

  let t = $state.raw<PeekTrack | null>(null);
  let received = 0;
  let now = $state(performance.now());
  let art = $state<string | null>(null);
  let tint = $state<string | null>(null);
  let open = $state(false);
  let out = $state(false);
  // Bumped on every show so the entrance animation replays.
  let count = $state(0);

  // This window is made on demand: say when it can take "tunepeek-show".
  Promise.all([
    listen("tunepeek-show", () => {
      out = false;
      open = true;
      hovering = false;
      count++;
      arm();
    }),
    listen("tunepeek-out", () => {
      out = true;
      open = false;
      clearTimeout(hideTimer);
    }),
    listen<PeekTrack | null>("tunepeek-state", (e) => receive(e.payload)),
    listen<{ key: string; art: string | null }>("tunepeek-art", (e) => {
      if (e.payload.key === t?.key) setArt(e.payload.art);
    }),
  ]).then(() => invoke("popup_ready"));

  $effect(() => {
    if (!open) return;
    const id = setInterval(() => (now = performance.now()), 250);
    return () => clearInterval(id);
  });

  function receive(next: PeekTrack | null) {
    const changed = next?.key !== t?.key;
    received = now = performance.now();
    t = next;
    if (changed) {
      setArt(null);
      findLyrics(next);
    }
  }

  // ---- close after a while without the pointer on the card
  let hideTimer: ReturnType<typeof setTimeout> | undefined;
  let hovering = false;
  let dragging = false;
  function arm() {
    clearTimeout(hideTimer);
    if (!open || hovering || dragging || !cfg.autoHideSecs) return;
    hideTimer = setTimeout(() => invoke("tunepeek_hide"), cfg.autoHideSecs * 1000);
  }
  function hover(on: boolean) {
    hovering = on;
    arm();
  }
  function drag(on: boolean) {
    dragging = on;
    arm();
  }

  // ---- cover, and a tint taken from its strongest color
  function setArt(url: string | null) {
    art = url;
    tint = null;
    if (!url) return;
    const img = new Image();
    img.onload = () => {
      if (art === url) tint = mainColor(img);
    };
    img.src = url;
  }
  function mainColor(img: HTMLImageElement): string | null {
    const c = document.createElement("canvas");
    c.width = c.height = 24;
    const g = c.getContext("2d", { willReadFrequently: true });
    if (!g) return null;
    g.drawImage(img, 0, 0, 24, 24);
    const d = g.getImageData(0, 0, 24, 24).data;
    const sum = [0, 0, 0];
    let total = 0;
    for (let i = 0; i < d.length; i += 4) {
      const hi = Math.max(d[i], d[i + 1], d[i + 2]);
      const lo = Math.min(d[i], d[i + 1], d[i + 2]);
      const weight = (hi ? (hi - lo) / hi : 0) ** 2 * (hi / 255) + 0.001;
      for (let k = 0; k < 3; k++) sum[k] += d[i + k] * weight;
      total += weight;
    }
    const rgb = sum.map((v) => v / total);
    const lift = Math.max(1, 150 / Math.max(1, ...rgb)); // dark covers still give a visible color
    return `rgb(${rgb.map((v) => Math.min(255, Math.round(v * lift))).join(" ")})`;
  }

  // ---- synced lyrics
  const found = new Map<string, LyricLine[]>();
  let lines = $state.raw<LyricLine[]>([]);
  let note = $state("");
  let lyricTimer: ReturnType<typeof setTimeout> | undefined;
  let noteTimer: ReturnType<typeof setTimeout> | undefined;
  function say(text: string, ms = 0) {
    clearTimeout(noteTimer);
    note = text;
    if (ms) noteTimer = setTimeout(() => (note = ""), ms);
  }
  function findLyrics(track: PeekTrack | null) {
    clearTimeout(lyricTimer);
    lines = [];
    say("");
    if (!track?.title || !cfg.lyrics) return;
    const id = `${track.artist}|${track.title}`.toLowerCase();
    const known = found.get(id);
    if (known) return void (lines = known);
    say("Searching for lyrics…");
    // Players can change a new track's details a few times in a row: look once they settle.
    lyricTimer = setTimeout(async () => {
      const { artist, title, album } = track;
      try {
        const raw = await invoke<string | null>("tunepeek_lyrics", { artist, title, album, duration: Math.round(track.duration) });
        const got = raw ? parseLrc(raw) : [];
        found.set(id, got);
        if (t?.key !== track.key) return;
        lines = got;
        if (got.length) say("");
        else say("No synced lyrics found", 4000);
      } catch (e) {
        console.error("lyrics", e);
        if (t?.key === track.key) say("Couldn't reach the lyrics service", 4000);
      }
    }, 400);
  }
  // Turned on while a track is showing.
  let hadLyrics = store.s!.tunePeek.lyrics;
  $effect(() => {
    if (cfg.lyrics && !hadLyrics) findLyrics(t);
    hadLyrics = cfg.lyrics;
  });

  // ---- position
  let scrub = $state<number | null>(null);
  const pos = $derived.by(() => {
    if (!t) return 0;
    const p = t.position + (t.playing ? Math.max(0, now - received) / 1000 : 0);
    return t.duration > 0 ? Math.min(t.duration, p) : p;
  });
  const shown = $derived(scrub ?? pos);
  const lyric = $derived(lineAt(lines, shown) || note);
  function seek(seconds: number) {
    if (!t) return;
    invoke("tunepeek_seek", { source: t.source, seconds });
    // Keep showing the picked spot until the player reports it.
    setTimeout(() => scrub === seconds && (scrub = null), 700);
  }

  // ---- the player's own volume
  let picked = $state<number | null>(null);
  let pickedTimer: ReturnType<typeof setTimeout> | undefined;
  const level = $derived(picked ?? Math.round((t?.volume ?? 0) * 100));
  const hasVolume = $derived(t?.volume != null);
  function setVolume(v: number) {
    if (!t || !hasVolume) return;
    picked = Math.min(100, Math.max(0, v));
    invoke("set_app_volume", { source: t.source, volume: picked / 100 });
    clearTimeout(pickedTimer);
    pickedTimer = setTimeout(() => (picked = null), 1200);
  }
  function wheel(e: WheelEvent) {
    e.preventDefault();
    setVolume(level + (e.deltaY < 0 ? 5 : -5));
  }

  function act(action: "playPause" | "next" | "prev") {
    if (t) invoke("tunepeek_command", { source: t.source, action });
  }
</script>

<svelte:window onpointerup={() => drag(false)} onpointercancel={() => drag(false)} oncontextmenu={(e) => e.preventDefault()} />

{#key count}
  {#if count}
    <div
      class="surface peek"
      class:out
      role="group"
      aria-label="Now playing"
      style:--accent={cfg.accent ? tint : null}
      style:--tinted={cfg.accent && tint ? 1 : 0}
      onpointerenter={() => hover(true)}
      onpointermove={() => hovering || hover(true)}
      onpointerleave={() => hover(false)}
      onwheel={wheel}
    >
      <div class="top">
        <div class="art">
          {#if art}
            <img src={art} alt="" in:fade={{ duration: 200 }} />
          {:else}
            <Icon name="music" size={26} />
          {/if}
        </div>
        <div class="meta">
          <div class="title">{t ? t.title || "Unknown title" : "Nothing playing"}</div>
          <div class="artist">
            {t ? [t.artist, t.sourceName].filter(Boolean).join(" · ") : cfg.sources.trim() ? `Waiting for ${cfg.sources}` : "Start some music"}
          </div>
          <div class="controls">
            <button class="icon-btn" disabled={!t?.canPrev} onclick={() => act("prev")} aria-label="Previous"><Icon name="prev" size={16} /></button>
            <button class="btn primary round" disabled={!t} onclick={() => act("playPause")} aria-label={t?.playing ? "Pause" : "Play"}>
              <Icon name={t?.playing ? "pause" : "play"} size={16} />
            </button>
            <button class="icon-btn" disabled={!t?.canNext} onclick={() => act("next")} aria-label="Next"><Icon name="next" size={16} /></button>
            <div class="volume" title="Scroll anywhere on the card to change the volume">
              <Icon name={speakerIcon(level, false)} size={16} />
              <input
                class="range"
                type="range"
                min="0"
                max="100"
                value={level}
                style:--val={level}
                disabled={!hasVolume}
                onpointerdown={() => drag(true)}
                oninput={(e) => setVolume(+e.currentTarget.value)}
                aria-label="Player volume"
              />
            </div>
          </div>
        </div>
      </div>
      <div class="progress">
        <span>{mmss(shown)}</span>
        <input
          class="range"
          type="range"
          min="0"
          max={Math.max(1, t?.duration ?? 1)}
          step="0.1"
          value={shown}
          style:--val={t?.duration ? (shown / t.duration) * 100 : 0}
          disabled={!t?.canSeek}
          onpointerdown={() => drag(true)}
          oninput={(e) => (scrub = +e.currentTarget.value)}
          onchange={(e) => seek(+e.currentTarget.value)}
          aria-label="Playback position"
          aria-valuetext={mmss(shown)}
        />
        <span>{mmss(t?.duration ?? 0)}</span>
      </div>
      {#if cfg.lyrics}
        <div class="lyric">
          {#key lyric}<span in:fade={{ duration: 200 }}>{lyric}</span>{/key}
        </div>
      {/if}
    </div>
  {/if}
{/key}

<style>
  .peek {
    display: flex;
    flex-direction: column;
    justify-content: center;
    gap: 8px;
    padding: 12px 16px;
    background:
      linear-gradient(135deg, color-mix(in srgb, var(--accent) calc(var(--tinted) * 26%), transparent), transparent 75%),
      var(--surface);
  }
  .top {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .art {
    flex: none;
    display: grid;
    place-items: center;
    width: 72px;
    height: 72px;
    border-radius: 8px;
    overflow: hidden;
    background: var(--raised);
    color: var(--text-faint);
  }
  .art img {
    width: 100%;
    height: 100%;
    object-fit: cover;
  }
  .meta {
    flex: 1;
    min-width: 0;
  }
  .title,
  .artist {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .title {
    font: 600 14px/1.3 var(--font-display);
  }
  .artist {
    font-size: 12px;
    color: var(--text-dim);
  }
  .controls {
    display: flex;
    align-items: center;
    gap: 2px;
    margin: 4px 0 0 -6px;
  }
  .controls .round {
    width: 32px;
    height: 32px;
  }
  .volume {
    display: flex;
    align-items: center;
    gap: 6px;
    width: 120px;
    margin-left: auto;
    color: var(--text-dim);
  }
  .progress {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 11px;
    color: var(--text-dim);
    font-variant-numeric: tabular-nums;
  }
  .lyric {
    height: 20px;
    text-align: center;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
