<script lang="ts">
  import type { Fan, FoundConsole, Settings, SettingsPatch } from '@aircon/api';

  import { api } from '../lib/api';
  import Stepper from '../lib/components/Stepper.svelte';
  import Favourite from '../lib/components/Favourite.svelte';
  import Switch from '../lib/components/Switch.svelte';
  import { ago, deg } from '../lib/format';
  import { live } from '../lib/live.svelte';

  const s = $derived(live.settings);
  const current = $derived(live.state);
  const zones = $derived(current?.zones ?? []);
  const ac = $derived(current?.ac);

  const save = (patch: SettingsPatch) => live.patchSettings(patch);
  const mins = (v: number) => `${v} min`;

  function toggleZone(current: Settings, n: number, on: boolean) {
    const set = new Set(current.zones ?? []);
    if (on) set.add(n);
    else set.delete(n);
    void save({ zones: [...set].sort((a, b) => a - b) });
  }

  const fanLevels = ['low', 'medium', 'high'] as const;

  function setCap(current: Settings, n: number, fan: Fan) {
    const caps = { ...current.max_fan };
    // High is no limit: leave the room out.
    if (fan === 'high') delete caps[n];
    else caps[n] = fan;
    void save({ max_fan: caps });
  }

  // A draft, seeded when editing starts: the 5 s poll mustn't overwrite what's being typed.
  let editing = $state(false);
  let host = $state('');
  let port = $state(9005);
  let saving = $state(false);

  function editAddress() {
    host = current?.airtouch.host ?? '';
    port = current?.airtouch.port ?? 9005;
    found = null;
    editing = true;
  }

  async function saveAddress(e: SubmitEvent) {
    e.preventDefault();
    // Only what changed: an untouched host keeps following AIRCON_AIRTOUCH_HOST.
    const patch: SettingsPatch = {};
    if (host.trim() !== current?.airtouch.host) patch.airtouch_host = host.trim();
    if (port !== current?.airtouch.port) patch.airtouch_port = port;
    if (Object.keys(patch).length === 0) {
      editing = false;
      return;
    }
    saving = true;
    const ok = await live.patchSettings(patch);
    saving = false;
    if (!ok) return;
    editing = false;
    // The new console usually answers within a second; don't wait for the next poll.
    setTimeout(() => void live.refresh(), 1500);
  }

  let found = $state<FoundConsole[] | null>(null);
  let searching = $state(false);

  function pick(c: FoundConsole) {
    host = c.host;
    port = 9005;
  }

  async function find() {
    const ip = host.trim();
    const near = /^\d{1,3}(\.\d{1,3}){3}$/.test(ip) ? ip : undefined;
    searching = true;
    try {
      found = (await api.discover(near)).consoles;
      if (found.length === 1) pick(found[0]);
      else if (found.length === 0)
        live.flash(`No AirTouch found here${near ? ` or on ${near.replace(/\.\d+$/, '.0/24')}` : ''}`);
    } catch (e) {
      live.flash(e instanceof Error ? e.message : String(e));
    } finally {
      searching = false;
    }
  }

  let testing = $state(false);
  async function test() {
    testing = true;
    try {
      live.state = await api.tick();
      live.flash(live.state.airtouch.connected ? 'AirTouch answered' : "AirTouch didn't answer");
    } catch (e) {
      live.flash(e instanceof Error ? e.message : String(e));
    } finally {
      testing = false;
    }
  }
</script>

{#snippet row(label: string, sub: string, first = false)}
  <div class="flex min-w-0 flex-1 flex-col gap-0.5">
    <span class="text-[15px] font-semibold">{label}</span>
    <span class="text-[13px] leading-snug text-mu">{sub}</span>
  </div>
{/snippet}

<div class="px-5 pt-5 pb-2 md:px-0">
  <h1 class="m-0 text-[28px] font-semibold tracking-[-0.02em]">Settings</h1>
</div>

{#if !s}
  <p class="mx-4 rounded-[20px] bg-s1 p-6 text-sm text-mu md:mx-0">Loading settings…</p>
{:else}
  {@const card = 'overflow-hidden rounded-[20px] bg-s1'}
  {@const line = 'flex items-center gap-3 py-3 pr-3 pl-4'}
  <div class="flex flex-col gap-2 px-4 md:max-w-2xl md:px-0">
    <h2 class="m-0 px-1 pt-4 text-[13px] font-semibold text-mu">Homepage favourites</h2>
    <div class="rounded-[18px] bg-s1 px-4">
      {#each zones as zone (zone.number)}
        <div class="flex min-h-11 items-center justify-between border-b border-line last:border-0">
          <span class="text-[15px]">{zone.name}</span>
          <Favourite {zone} />
        </div>
      {:else}
        <p class="py-3 text-sm text-mu">Waiting for rooms from AirTouch.</p>
      {/each}
    </div>

    <h2 class="m-0 px-1 pt-4 text-[13px] font-semibold text-mu">Controller</h2>
    <div class={card}>
      <div class={line}>
        {@render row(
          'Controller enabled',
          s.enabled ? 'Climate is adjusting fan, AC setpoint and dampers' : 'Off — rooms keep their last opening',
        )}
        <Switch setting checked={s.enabled} label="Controller enabled" onchange={(v) => save({ enabled: v })} />
      </div>
      <div class={[line, 'border-t border-line']}>
        {@render row('Dry run', 'Log decisions without sending them to the AC')}
        <Switch setting checked={s.dry_run} label="Dry run" onchange={(v) => save({ dry_run: v })} />
      </div>
    </div>

    <h2 class="m-0 px-1 pt-4 text-[13px] font-semibold text-mu">Decisions</h2>
    <div class={card}>
      <div class={line}>
        {@render row('Deadband', 'AC back on when a room drifts this far past target')}
        <Stepper value={s.deadband} step={0.5} min={0.5} max={4} label="deadband" format={(v) => deg(v)}
          onchange={(v) => save({ deadband: v })} />
      </div>
      <div class={[line, 'border-t border-line']}>
        {@render row('Fan High at', 'Worst room this far from target')}
        <Stepper value={s.fan_high_at} step={0.5} min={s.fan_medium_at + 0.5} max={5} label="fan High threshold"
          format={(v) => deg(v)} onchange={(v) => save({ fan_high_at: v })} />
      </div>
      <div class={[line, 'border-t border-line']}>
        {@render row('Fan Medium at', 'Below this the fan runs Low')}
        <Stepper value={s.fan_medium_at} step={0.5} min={0.5} max={s.fan_high_at - 0.5}
          label="fan Medium threshold" format={(v) => deg(v)} onchange={(v) => save({ fan_medium_at: v })} />
      </div>
      <div class={[line, 'border-t border-line']}>
        {@render row('Ease off within', 'Closer than this, the compressor idles so the air comes out milder')}
        <Stepper value={s.ease_within} step={0.5} min={0} max={3} label="ease off within"
          format={(v) => (v ? deg(v) : 'Off')} onchange={(v) => save({ ease_within: v })} />
      </div>
      <div class="border-t border-line px-4 pt-3 pb-4">
        <div aria-hidden="true" class="flex h-2 overflow-hidden rounded-full">
          <span class="bg-cool opacity-30" style:flex={s.fan_medium_at}></span>
          <span class="bg-cool opacity-60" style:flex={s.fan_high_at - s.fan_medium_at}></span>
          <span class="bg-cool" style:flex={Math.max(0.2, 3 - s.fan_high_at)}></span>
        </div>
        <div class="flex justify-between pt-1.5 text-[11px] text-mu">
          <span>0° Low</span><span>{deg(s.fan_medium_at)} Medium</span><span>{deg(s.fan_high_at)} High</span><span>3°+</span>
        </div>
        <p class="m-0 pt-2 text-[11px] text-mu">
          Steps back down to Medium under {deg(s.fan_high_at - s.fan_hysteresis)} and to Low under
          {deg(Math.max(s.ease_within, s.fan_medium_at - s.fan_hysteresis))}; always Low within the ease-off band
        </p>
      </div>
    </div>

    <h2 class="m-0 px-1 pt-4 text-[13px] font-semibold text-mu">Dampers</h2>
    <div class={card}>
      <div class={line}>
        {@render row('Fully open from', 'A room this far from target gets all the air it can')}
        <Stepper value={s.damper_full_at} step={0.5} min={0.5} max={3} label="fully open from"
          format={(v) => deg(v)} onchange={(v) => save({ damper_full_at: v })} />
      </div>
      <div class={[line, 'border-t border-line']}>
        {@render row('At target', 'Opening for a room that has reached target')}
        <Stepper value={s.damper_min} step={5} min={0} max={50} label="opening at target"
          format={(v) => `${v}%`} onchange={(v) => save({ damper_min: v })} />
      </div>
      <p class="m-0 border-t border-line px-4 py-3 text-[13px] leading-snug text-mu">
        The room furthest from target opens at least enough that the rooms on add up to 100%, so nothing
        spills.
      </p>
    </div>

    <h2 class="m-0 px-1 pt-4 text-[13px] font-semibold text-mu">Fan limit per room</h2>
    <div class={card}>
      {#each zones as z, i (z.number)}
        {@const cap = s.max_fan[z.number] ?? 'high'}
        <div class={[line, i && 'border-t border-line']}>
          <span class="min-w-0 flex-1 text-[15px] font-semibold">{z.name}</span>
          <div role="radiogroup" aria-label="{z.name} fan limit" class="flex rounded-xl bg-s2 p-0.5">
            {#each fanLevels as f (f)}
              <button type="button" role="radio" aria-checked={cap === f} onclick={() => setCap(s, z.number, f)}
                class={['min-h-9 rounded-[10px] px-3 text-[13px] font-semibold capitalize',
                  cap === f ? 'bg-s1 text-tx shadow-sm' : 'text-mu']}>{f}</button>
            {/each}
          </div>
        </div>
      {/each}
      <p class="m-0 border-t border-line px-4 py-3 text-[13px] leading-snug text-mu">
        The fastest a room can push the fan, however far it is from target; on Medium it also pulls the AC setpoint by two thirds of its gap, on Low by a third. Small rooms get a cold draft on
        High; the fan still goes higher when a bigger room needs it.
      </p>
    </div>

    <h2 class="m-0 px-1 pt-4 text-[13px] font-semibold text-mu">Timing</h2>
    <div class={card}>
      <div class={line}>
        {@render row('Min on/off time', 'Protects the compressor from short cycling')}
        <Stepper value={s.min_on_minutes} step={1} min={3} max={15} label="minimum on/off time" format={mins}
          onchange={(v) => save({ min_on_minutes: v, min_off_minutes: v })} />
      </div>
      <div class={[line, 'border-t border-line']}>
        {@render row('Pause after app change', 'When someone uses the AirTouch app')}
        <Stepper value={s.manual_pause_minutes} step={5} min={5} max={120} label="pause after app change"
          format={mins} onchange={(v) => save({ manual_pause_minutes: v })} />
      </div>
      <div class={[line, 'border-t border-line justify-between py-4']}>
        <span class="text-[15px] font-semibold">Check every</span>
        <span class="text-[15px] text-mu">{s.tick_seconds} s</span>
      </div>
    </div>

    <h2 class="m-0 px-1 pt-4 text-[13px] font-semibold text-mu">Rooms that count</h2>
    <fieldset class={[card, 'm-0 border-0 p-0']}>
      <legend class="sr-only">Rooms that count</legend>
      <label class={[line, 'cursor-pointer']}>
        <input type="radio" name="scope" class="size-5 accent-[var(--cool)]" checked={s.zones == null}
          onchange={() => save({ zones: null })} />
        {@render row('Whichever rooms are on', 'Default — follows AirTouch')}
      </label>
      <label class={[line, 'cursor-pointer border-t border-line']}>
        <input type="radio" name="scope" class="size-5 accent-[var(--cool)]" checked={s.zones != null}
          onchange={() => save({ zones: zones.filter((z) => z.on).map((z) => z.number) })} />
        {@render row('Only these rooms', 'Others are ignored even when on')}
      </label>
      {#if s.zones != null}
        <div class="grid grid-cols-2 gap-1 border-t border-line px-4 py-3">
          {#each zones as z (z.number)}
            <label class="flex min-h-11 cursor-pointer items-center gap-2.5 text-[15px]">
              <input type="checkbox" class="size-5 accent-[var(--cool)]" checked={s.zones.includes(z.number)}
                onchange={(e) => toggleZone(s, z.number, e.currentTarget.checked)} />
              {z.name}
            </label>
          {/each}
        </div>
      {/if}
    </fieldset>

    <h2 class="m-0 px-1 pt-4 text-[13px] font-semibold text-mu">AirTouch</h2>
    <div class={[card, 'flex flex-col gap-3 p-4']}>
      <div class="flex items-center justify-between">
        <span class="flex items-center gap-2 text-[15px] font-semibold">
          <span class={['size-2 rounded-full', current?.airtouch.connected ? 'bg-cool' : 'bg-err']}></span>
          {current?.airtouch.connected ? 'Connected' : 'Not connected'}
        </span>
        <span class="text-[13px] text-mu">last reply {ago(current?.airtouch.last_packet_at, live.now)}</span>
      </div>
      {#if editing}
        {@const field = 'min-h-11 w-full rounded-xl bg-s2 px-3 text-[15px]'}
        <form class="flex flex-col gap-3" onsubmit={saveAddress}>
          <div class="grid grid-cols-[1fr_6rem] gap-2">
            <label class="flex flex-col gap-1 text-[13px] text-mu">
              IP address
              <input class={field} bind:value={host} required autocomplete="off" autocapitalize="off"
                spellcheck="false" pattern="[^\s:]+" placeholder="192.168.1.20" />
            </label>
            <label class="flex flex-col gap-1 text-[13px] text-mu">
              Port
              <input class={field} type="number" bind:value={port} required min="1" max="65535" />
            </label>
          </div>
          {#if found?.length}
            <div class="flex flex-col gap-1">
              {#each found as c (c.host)}
                <button type="button" onclick={() => pick(c)} aria-pressed={host === c.host}
                  class={['flex min-h-11 items-center justify-between gap-3 rounded-xl px-3 text-left',
                    host === c.host ? 'bg-cool-bg text-cool' : 'bg-s2']}>
                  <span class="text-[15px] font-semibold">{c.name}</span>
                  <span class="text-[13px]">{c.host}</span>
                </button>
              {/each}
            </div>
          {/if}
          <div class="flex gap-2">
            <button type="submit" disabled={saving}
              class="min-h-11 rounded-xl bg-cool px-4 text-sm font-semibold text-on disabled:opacity-50"
              >{saving ? 'Saving…' : 'Save'}</button
            >
            <button type="button" disabled={saving} onclick={() => (editing = false)}
              class="min-h-11 rounded-xl border border-line px-4 text-sm font-semibold">Cancel</button
            >
            <button type="button" disabled={searching || saving} onclick={find}
              class="ml-auto min-h-11 rounded-xl border border-line px-4 text-sm font-semibold disabled:opacity-50"
              >{searching ? 'Searching…' : 'Find'}</button
            >
          </div>
          <p class="m-0 text-[13px] leading-snug text-mu">
            Find searches the controller's network and every address in the /24 of the IP above.
          </p>
        </form>
      {/if}
      <dl class="m-0 grid grid-cols-[auto_1fr] gap-x-6 gap-y-2 text-sm">
        {#if !editing}
          <dt class="text-mu">Address</dt>
          <dd class="m-0">{current?.airtouch.host ?? '—'}:{current?.airtouch.port ?? 9005}</dd>
        {/if}
        <dt class="text-mu">Console</dt><dd class="m-0">{current?.airtouch.console_version ?? '—'}</dd>
        <dt class="text-mu">Rooms</dt><dd class="m-0">{zones.length}</dd>
        {#if ac}
          <dt class="text-mu">Cool limits</dt><dd class="m-0">{ac.limits.cool[0]}–{ac.limits.cool[1]}°</dd>
          <dt class="text-mu">Heat limits</dt><dd class="m-0">{ac.limits.heat[0]}–{ac.limits.heat[1]}°</dd>
        {/if}
        {#if current?.airtouch.last_error && !current.airtouch.connected}
          <dt class="text-mu">Error</dt><dd class="m-0 text-err">{current.airtouch.last_error}</dd>
        {/if}
      </dl>
      {#if !editing}
        <div class="flex gap-2">
          <button type="button" disabled={testing} onclick={test}
            class="min-h-11 rounded-xl border border-line px-4 text-sm font-semibold disabled:opacity-50"
            >{testing ? 'Checking…' : 'Test connection'}</button
          >
          <button type="button" onclick={editAddress}
            class="min-h-11 rounded-xl border border-line px-4 text-sm font-semibold">Change address</button
          >
        </div>
      {/if}
    </div>

    {#if current}
      <h2 class="m-0 px-1 pt-4 text-[13px] font-semibold text-mu">About</h2>
      <div class={[card, 'p-4']}>
        <dl class="m-0 grid grid-cols-[auto_1fr] gap-x-6 gap-y-2 text-sm">
          <dt class="text-mu">Version</dt><dd class="m-0">{current.build.version}</dd>
          {#if current.build.commit}
            <dt class="text-mu">Commit</dt><dd class="m-0 font-mono">{current.build.commit}</dd>
          {/if}
        </dl>
      </div>
    {/if}
  </div>
{/if}
