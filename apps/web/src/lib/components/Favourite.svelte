<script lang="ts">
  import type { ZoneState } from '@aircon/api';
  import { Star } from '@lucide/svelte';
  import { api } from '../api';
  import { live } from '../live.svelte';

  let { zone }: { zone: ZoneState } = $props();
  let pending = $state(false);
  const selected = $derived(live.state?.favourites.includes(zone.number) ?? false);
  const label = $derived(`${zone.name} · Homepage favourite`);

  async function toggle() {
    pending = true;
    try {
      await api.setFavourite(zone.number, !selected);
      await live.refresh();
    } catch {
      live.flash(`Couldn’t save the favourite for ${zone.name}`);
    } finally {
      pending = false;
    }
  }
</script>

<button type="button" aria-label={label} title={label} aria-pressed={selected}
  disabled={pending} onclick={toggle}
  class={['grid size-8 shrink-0 place-items-center rounded-md hover:bg-s2', selected ? 'text-warm' : 'text-mu']}>
  <Star size={16} fill={selected ? 'currentColor' : 'none'} aria-hidden="true" />
</button>
