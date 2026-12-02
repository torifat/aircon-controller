<script lang="ts">
  import { CircleAlert, Fan, Power, Snowflake, Sun, Unplug } from '@lucide/svelte';
  import { api } from '../lib/api';
  import { deg } from '../lib/format';
  import { hero } from '../lib/hero';
  import { live } from '../lib/live.svelte';

  live.start();
  let pending = $state<number[]>([]);
  let failure = $state('');
  let online = $derived(!live.error && live.state?.airtouch.connected);
  let status = $derived(live.error ? 'Offline' : live.state ? hero(live.state, live.settings).pill : 'Connecting');

  let ac = $derived(live.state?.ac);
  let ModeIcon = $derived.by(() => {
    if (failure || live.state?.controller.status === 'error') return CircleAlert;
    if (!online) return Unplug;
    if (!ac?.on) return Power;
    if (ac.direction === 'cool') return Snowflake;
    if (ac.direction === 'heat') return Sun;
    return Fan;
  });
  let linkLabel = $derived(`Open Climate · ${failure || status}`);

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
  <a href="/" target="_top" title={linkLabel} aria-label={linkLabel}
    class:cool={ModeIcon === Snowflake} class:warm={ModeIcon === Sun} class:alert={ModeIcon === CircleAlert}>
    <ModeIcon size={24} strokeWidth={1.6} aria-hidden="true" />
  </a>
  {#each live.state?.favourites ?? [] as number (number)}
    {@const room = live.state?.zones.find((z) => z.number === number)}
    {#if room}
      {@const name = room.name}
      <button
        type="button"
        role="switch"
        aria-label={name}
        aria-checked={room.on}
        aria-describedby={'temps-' + number}
        class:on={online && room.on}
        title={name + (room.on ? ' · On' : ' · Off')}
        disabled={!online || pending.includes(number)}
        onclick={() => toggle(number, !room.on)}
      >
        <span class="name">{name}</span>
        <span class="temps" id={'temps-' + number}>
          <span class="sr-only">Current </span>{deg(online ? room.temperature : null)}<span class="target">
            / <span class="sr-only">target </span>{deg(online ? room.target : null)}</span>
        </span>
      </button>
    {/if}
  {/each}
  {#if live.state?.favourites.length === 0}
    <small>Choose rooms in Climate Settings → Homepage favourites.</small>
  {/if}
  <span role="status" class="sr-only">{failure || status}</span>
</main>

<style>
  :global(html), :global(body) { background: transparent; }
  main {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: 4px 6px;
    min-height: 68px;
    padding: 3px;
    color: #e1e6ed;
  }
  a {
    display: grid;
    place-items: center;
    width: 44px;
    height: 44px;
    border-radius: 8px;
    color: #aab4c1;
  }
  .cool { color: #89cbf2; }
  .warm { color: #eabc77; }
  .alert { color: #f39b8e; }
  button {
    display: grid;
    align-content: center;
    min-width: 104px;
    height: 44px;
    padding: 0 10px;
    border: 1px solid #ffffff2b;
    border-radius: 8px;
    background: #171b20aa;
    text-align: left;
  }
  button.on { background: #82cc9b20; border-color: #8bc6a599; }
  button:enabled:hover, a:hover { box-shadow: inset 0 0 0 1px #ffffff55; }
  button:disabled { opacity: 0.65; }
  .name { font-size: 14px; line-height: 17px; font-weight: 500; }
  .temps { font-size: 13px; line-height: 16px; font-weight: 400; white-space: nowrap; }
  .target { color: #aab4c1; }
</style>
