<script lang="ts">
  // Settings › Add-ons: TunePeek (built in) and HoverConvert (downloaded when first turned on).
  import { invoke } from "@tauri-apps/api/core";
  import { hotkeyStatus, hoverConvert } from "../lib/live.svelte";
  import { store } from "../lib/settings.svelte";
  import type { Corner, Settings, TunePeekSettings } from "../lib/types";
  import ShortcutRecorder from "./ShortcutRecorder.svelte";
  import UpdateRow from "./UpdateRow.svelte";

  let { set }: { set: <K extends keyof Settings>(key: K, value: Settings[K]) => void } = $props();

  const s = $derived(store.s!);
  const tp = $derived(s.tunePeek);
  const keys = hotkeyStatus();
  const hc = hoverConvert();

  const peek = (patch: Partial<TunePeekSettings>) => set("tunePeek", { ...tp, ...patch });
  const whole = (text: string, max: number) => Math.min(max, Math.max(0, Math.round(Number(text) || 0)));

  const CORNERS: [Corner, string][] = [
    ["top-left", "Top left"],
    ["top-center", "Top center"],
    ["top-right", "Top right"],
    ["center", "Center"],
    ["bottom-left", "Bottom left"],
    ["bottom-center", "Bottom center"],
    ["bottom-right", "Bottom right"],
  ];

  const running = $derived(hc.v.status === "running");
  let checking = $state(false);
  /** How the last check went, when it found nothing new. */
  let checked = $state("");
  async function checkHoverConvert() {
    checking = true;
    checked = "";
    try {
      // A new version arrives through the state, like one found in the background.
      if (!(await invoke<string | null>("hoverconvert_check"))) checked = "You have the latest version.";
    } catch (e) {
      checked = `Couldn't check for updates: ${e}`;
    } finally {
      checking = false;
    }
  }
  const hcStatus = $derived.by(() => {
    const v = hc.v.version ? ` ${hc.v.version}` : "";
    switch (hc.v.status) {
      case "off":
        return "Off";
      case "downloading":
        return hc.v.progress == null ? "Preparing the download…" : `Downloading… ${hc.v.progress}%`;
      case "starting":
        return "Starting…";
      case "running":
        return `Version${v} is running`;
      case "external":
        return "The standalone HoverConvert app is running, so Covebar leaves converting to it";
      case "error":
        return "Not running";
    }
  });
</script>

{#snippet toggle(label: string, hint: string, checked: boolean, onpick: (v: boolean) => void)}
  <label class="row">
    <span class="text"><span class="label">{label}</span><span class="hint">{hint}</span></span>
    <input type="checkbox" class="switch" {checked} onchange={(e) => onpick(e.currentTarget.checked)} />
  </label>
{/snippet}

<div class="group">
  {@render toggle("TunePeek", "A now-playing card with synced lyrics that opens with a shortcut, over any app", tp.enabled, (v) => peek({ enabled: v }))}
  {#if tp.enabled}
    <div class="row">
      <span class="text">
        <span class="label">Shortcut</span>
        <span class="hint">Keys, or a mouse side button. The same shortcut, Esc or a click elsewhere closes the card</span>
      </span>
      <div>
        <ShortcutRecorder
          mouse
          value={s.hotkeys.tunePeek}
          fallback="Ctrl+Alt+M"
          status={keys.v.tunePeek}
          onchange={(v) => set("hotkeys", { ...s.hotkeys, tunePeek: v })}
        />
      </div>
    </div>
    <div class="row">
      <span class="text"><span class="label">Position</span></span>
      <select value={tp.corner} onchange={(e) => peek({ corner: e.currentTarget.value as Corner })} aria-label="Position">
        {#each CORNERS as [v, text]}<option value={v}>{text}</option>{/each}
      </select>
      <select
        value={tp.monitor}
        onchange={(e) => peek({ monitor: e.currentTarget.value as TunePeekSettings["monitor"] })}
        aria-label="Screen"
      >
        <option value="cursor">Screen with the pointer</option>
        <option value="primary">Main screen</option>
      </select>
    </div>
    <label class="row">
      <span class="text"><span class="label">Distance to the screen edge</span></span>
      <input type="number" min="0" max="400" value={tp.margin} onchange={(e) => peek({ margin: whole(e.currentTarget.value, 400) })} />
      <span class="unit">px</span>
    </label>
    <label class="row">
      <span class="text"><span class="label">Close by itself after</span><span class="hint">0 keeps it open</span></span>
      <input
        type="number"
        min="0"
        max="120"
        value={tp.autoHideSecs}
        onchange={(e) => peek({ autoHideSecs: whole(e.currentTarget.value, 120) })}
      />
      <span class="unit">sec</span>
    </label>
    <label class="row">
      <span class="text">
        <span class="label">Players</span>
        <span class="hint">Words from the app's name, such as spotify, chrome. Leave empty for every player</span>
      </span>
      <input type="text" value={tp.sources} onchange={(e) => peek({ sources: e.currentTarget.value.trim() })} />
    </label>
    {@render toggle("Synced lyrics", "Looks up the song's title and artist on lrclib.net", tp.lyrics, (v) => peek({ lyrics: v }))}
    {@render toggle("Color from the cover", "Tints the card to match the album art", tp.accent, (v) => peek({ accent: v }))}
    <UpdateRow hint="TunePeek is built into Covebar and updates with it." />
    <div class="row actions"><button onclick={() => invoke("tunepeek_toggle")}>Show the card</button></div>
  {/if}
</div>

<div class="group">
  {@render toggle(
    "HoverConvert",
    "Hold Ctrl and nudge the mouse over a file in File Explorer to convert or compress it",
    s.hoverConvert,
    (v) => set("hoverConvert", v),
  )}
  {#if s.hoverConvert}
    <div class="row">
      <span class="text">
        <span class="label">{hcStatus}</span>
        {#if hc.v.message}<span class="hint bad">{hc.v.message}</span>{/if}
        {#if hc.v.update}<span class="hint">Version {hc.v.update} is available</span>
        {:else if checking || checked}<span class="hint">{checking ? "Checking…" : checked}</span>{/if}
      </span>
      {#if hc.v.status === "error"}
        <button onclick={() => invoke("hoverconvert_retry")}>Try again</button>
      {:else if hc.v.update}
        <button onclick={() => ((checked = ""), invoke("hoverconvert_update"))}>Update</button>
      {:else if running || hc.v.status === "external"}
        <button disabled={checking} onclick={checkHoverConvert}>{checking ? "Checking…" : "Check for updates"}</button>
      {/if}
    </div>
    {#if hc.v.status === "downloading"}
      <div class="progress"><span style:width="{hc.v.progress ?? 0}%"></span></div>
    {/if}
    <div class="row actions">
      <button disabled={!running} onclick={() => invoke("hoverconvert_command", { what: "howto" })}>How to use</button>
      <button disabled={!running} onclick={() => invoke("hoverconvert_command", { what: "tools" })}>Check optional tools</button>
      <button disabled={!running} onclick={() => invoke("hoverconvert_command", { what: "licenses" })}>Licenses</button>
      <button onclick={() => invoke("open_hoverconvert_logs")}>Log folder</button>
    </div>
  {/if}
</div>
{#if !s.hoverConvert}
  <p class="note">The first time you turn on HoverConvert, Covebar downloads it from GitHub (about 90 MB).</p>
{/if}

<style>
  .group {
    background: var(--raised);
    border: 1px solid var(--line);
    border-radius: 8px;
    margin-bottom: 10px;
  }
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 12px 16px;
    min-height: 60px;
  }
  .row + .row {
    border-top: 1px solid var(--line);
  }
  .text {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .hint,
  .note,
  .unit {
    color: var(--text-dim);
    font-size: 12px;
  }
  .hint.bad {
    color: var(--danger);
  }
  .unit {
    width: 22px;
  }
  .note {
    margin: 6px 2px 0;
  }
  .actions {
    border-top: 1px solid var(--line);
    flex-wrap: wrap;
    gap: 6px;
  }
  button:not(:global(.rec *)) {
    padding: 6px 12px;
    border-radius: 6px;
    border: 1px solid var(--line);
    transition: background-color var(--t-fast) var(--ease-out);
  }
  button:hover:not(:disabled) {
    background: var(--hover);
  }
  button:disabled {
    opacity: 0.4;
  }
  select,
  input[type="text"],
  input[type="number"] {
    height: 32px;
    padding: 0 8px;
    border-radius: 7px;
    border: 1px solid var(--line);
    background: var(--pressed);
    color: inherit;
    font: inherit;
  }
  option {
    background: var(--surface);
  }
  input[type="number"] {
    width: 72px;
  }
  input[type="text"] {
    width: 180px;
  }
  .progress {
    height: 4px;
    margin: 0 16px 12px;
    border-radius: 2px;
    background: color-mix(in srgb, var(--text) 12%, transparent);
    overflow: hidden;
  }
  .progress span {
    display: block;
    height: 100%;
    background: var(--accent);
    transition: width 200ms ease-out;
  }
</style>
