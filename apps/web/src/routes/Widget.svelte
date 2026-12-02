<script lang="ts">
  import { AirVent } from '@lucide/svelte';
  import { api } from '../lib/api';
  import { deg } from '../lib/format';
  import { hero } from '../lib/hero';
  import { live } from '../lib/live.svelte';

  const pins = [
    { number: 3, name: 'Study' },
    { number: 2, name: 'Mouni' },
    { number: 4, name: 'Guest Room' },
  ];
  live.start();
  let pending = $state<number[]>([]);
  let failure = $state('');
  let online = $derived(!live.error && live.state?.airtouch.connected);
  let status = $derived(live.error ? 'Offline' : live.state ? hero(live.state, live.settings).pill : 'Connecting');

  async function toggle(number: number, on: boolean) {
    if (!online || pending.includes(number)) return;
    pending = [...pending, number];
    failure = '';
    try {
      await api.patchZone(number, { on });
      await live.refresh();
    } catch {
      failure = 'Switch failed';
    } finally {
      pending = pending.filter((n) => n !== number);
    }
  }
</script>

<svelte:head><title>Climate · Rooms</title></svelte:head>
<main aria-label="Climate">
  <a href="/" target="_top" title="Open Climate">
    <AirVent size={26} strokeWidth={1.6} />
    <span><strong>Climate</strong><small aria-live="polite">{failure || status}</small></span>
  </a>
  <section aria-label="Pinned rooms">
    {#each pins as pin (pin.number)}
      {@const room = live.state?.zones.find((z) => z.number === pin.number)}
      {@const name = room?.name || pin.name}
      <button type="button" role="switch" aria-label={name} aria-checked={room?.on ?? false}
        disabled={!online || !room || pending.includes(pin.number)}
        onclick={() => room && toggle(pin.number, !room.on)}>
        <span class="name">{name}</span>
        <span class="temps" title="Current / target">{deg(online ? room?.temperature : null)}<span> / {deg(online ? room?.target : null)}</span></span>
        <i aria-hidden="true"></i>
      </button>
    {/each}
  </section>
</main>

<style>
  :global(html), :global(body) { background: transparent; }
  main { color: #e1e6ed; display: flex; align-items: center; min-height: 68px; gap: 18px; padding: 3px 6px; }
  a { display: flex; align-items: center; gap: 10px; padding: 4px; text-decoration: none; }
  a:hover strong { text-decoration: underline; }
  strong, small { display: block; }
  strong { font-size: 15px; font-weight: 550; }
  small { color: #acb8c7; font-size: 12px; }
  section { display: grid; grid-auto-flow: column; grid-template-rows: repeat(2, auto); gap: 0 16px; }
  button { display: grid; grid-template-columns: 1fr auto 25px; align-items: center; gap: 10px; padding: 4px 8px 4px 14px; min-height: 30px; border-left: 1px solid #ffffff22; font-size: 14px; text-align: left; }
  button:hover:enabled { background: #ffffff0d; }
  button:disabled { opacity: .6; }
  .temps { white-space: nowrap; font-variant-numeric: tabular-nums; font-weight: 550; }
  .temps span { color: #aab4c1; font-weight: 400; }
  i { width: 25px; height: 14px; border-radius: 10px; background: #55616f; padding: 2px; }
  i::after { content: ''; display: block; background: #edf2f5; width: 10px; height: 10px; border-radius: 50%; }
  [aria-checked=true] i { background: #457d66; }
  [aria-checked=true] i::after { transform: translateX(11px); }
  @media (max-width: 600px) {
    main { gap: 8px; }
    section { grid-auto-flow: row; flex: 1; }
    button { gap: 6px; }
    a { flex-direction: column; gap: 0; }
  }
</style>
