<script lang="ts">
  // A settings row that checks for a new Covebar and installs it.
  import { checkUpdate, installUpdate, updates, watchUpdates } from "../lib/updates.svelte";

  /** `hint` shows until there is something to say about a check. */
  let { hint }: { hint: string } = $props();
  watchUpdates();
</script>

<div class="row">
  <div class="text">
    <span class="label">{updates.found ? `Update to Covebar ${updates.found.version}` : "Updates"}</span>
    <span class="hint">{updates.note || hint}</span>
  </div>
  {#if updates.found}
    <button class="primary" disabled={updates.busy} onclick={installUpdate}>
      {updates.busy ? "Installing…" : "Install and restart"}
    </button>
  {:else}
    <button disabled={updates.busy} onclick={checkUpdate}>{updates.busy ? "Checking…" : "Check for updates"}</button>
  {/if}
</div>
{#if updates.percent != null}
  <div class="progress"><span style:width="{updates.percent}%"></span></div>
{/if}

<style>
  .row {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 12px 16px;
    min-height: 60px;
  }
  .row:not(:first-child) {
    border-top: 1px solid var(--line);
  }
  .text {
    flex: 1;
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .hint {
    color: var(--text-dim);
    font-size: 12px;
  }
  button {
    padding: 6px 12px;
    border-radius: 6px;
    border: 1px solid var(--line);
    transition: background-color var(--t-fast) var(--ease-out);
  }
  button:hover:not(:disabled, .primary) {
    background: var(--hover);
  }
  button:disabled {
    opacity: 0.4;
  }
  button.primary {
    background: var(--accent);
    border-color: transparent;
    color: var(--on-accent, #fff);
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
