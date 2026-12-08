<script lang="ts">
  import type { Placement } from "../lib/placement";

  interface Option {
    placement: Placement;
    angle: number;
  }

  interface Props {
    open: boolean;
    origin: { x: number; y: number } | null;
    placement: Placement | null;
    pinned: boolean;
    canClickThrough: boolean;
    onplace: (placement: Placement) => void;
    onclickthrough: () => void;
    onunpin: () => void;
    onclose: () => void;
  }

  let { open, origin, placement, pinned, canClickThrough, onplace, onclickthrough, onunpin, onclose }: Props = $props();

  // Placed clockwise so every sector sits where it moves the window.
  const options: Option[] = [
    { placement: "Top left", angle: -150 },
    { placement: "Top center", angle: -90 },
    { placement: "Top right", angle: -30 },
    { placement: "Bottom right", angle: 30 },
    { placement: "Bottom center", angle: 90 },
    { placement: "Bottom left", angle: 150 },
  ];

  const radiusOuter = 96;
  const radiusInner = 42;

  let hovered = $state<number | null>(null);
  let armed = $state(false);
  let pressedInside = $state(false);
  let originX = $state(0);
  let originY = $state(0);
  let wheelEl = $state<HTMLDivElement | null>(null);

  const activeLabel = $derived(hovered === null ? null : options[hovered].placement);

  function sectorPath(angle: number): string {
    const gap = 2.5;
    const a0 = angle - 30 + gap;
    const a1 = angle + 30 - gap;
    const point = (radius: number, degrees: number) => {
      const rad = (degrees * Math.PI) / 180;
      return `${(Math.cos(rad) * radius).toFixed(2)},${(Math.sin(rad) * radius).toFixed(2)}`;
    };
    return [
      `M${point(radiusOuter, a0)}`,
      `A${radiusOuter},${radiusOuter} 0 0 1 ${point(radiusOuter, a1)}`,
      `L${point(radiusInner, a1)}`,
      `A${radiusInner},${radiusInner} 0 0 0 ${point(radiusInner, a0)}`,
      "Z",
    ].join(" ");
  }

  $effect(() => {
    if (!open) return;
    armed = origin !== null;
    hovered = null;
    pressedInside = false;
    originX = origin?.x ?? 0;
    originY = origin?.y ?? 0;
  });

  function pick(clientX: number, clientY: number) {
    const el = wheelEl;
    if (!el) return;
    const rect = el.getBoundingClientRect();
    const half = Math.min(rect.width, rect.height) / 2;
    if (half <= 0) return;
    const dx = clientX - (rect.left + rect.width / 2);
    const dy = clientY - (rect.top + rect.height / 2);
    const distance = Math.hypot(dx, dy);
    if (distance < half * 0.24) {
      hovered = null;
      return;
    }
    if (!armed && distance > half * 1.08) {
      hovered = null;
      return;
    }
    if (armed && Math.hypot(clientX - originX, clientY - originY) < 10) {
      hovered = null;
      return;
    }
    const degrees = (Math.atan2(dy, dx) * 180) / Math.PI;
    let best = 0;
    let bestDelta = 361;
    options.forEach((option, index) => {
      const delta = Math.abs((((degrees - option.angle + 540) % 360) + 360) % 360 - 180);
      if (delta < bestDelta) {
        bestDelta = delta;
        best = index;
      }
    });
    hovered = best;
  }

  function choose(index: number) {
    const option = options[index];
    if (pinned && placement === option.placement) {
      onunpin();
      return;
    }
    onplace(option.placement);
  }

  function onPointerUp(event: PointerEvent) {
    if (!open) return;
    const target = event.target as Element | null;
    if (target?.closest?.(".pin-label, .pin-wheel-hub")) {
      pressedInside = false;
      return;
    }
    if (hovered !== null && (armed || pressedInside)) {
      choose(hovered);
    } else if (armed) {
      armed = false;
    } else if (pressedInside) {
      onclose();
    }
    pressedInside = false;
  }
</script>

<svelte:window
  onpointermove={(event) => {
    if (open) pick(event.clientX, event.clientY);
  }}
  onpointerup={onPointerUp}
  onpointercancel={() => {
    armed = false;
    hovered = null;
    pressedInside = false;
  }}
/>

{#if open}
  <div
    class="pin-wheel-layer"
    role="presentation"
    onpointerdown={(event) => {
      const target = event.target as Element;
      pressedInside = !target.closest(".pin-label, .pin-wheel-hub");
    }}
    oncontextmenu={(event) => event.preventDefault()}
  >
    <div class="pin-wheel" bind:this={wheelEl} role="group" aria-label="Pin position">
      <svg class="pin-wheel-svg" viewBox="-100 -100 200 200" aria-hidden="true">
        {#each options as option, index}
          <path
            class="sector"
            class:active={hovered === index}
            class:current={placement === option.placement}
            d={sectorPath(option.angle)}
            style="--i:{index}"
          />
        {/each}
      </svg>

      <div class="pin-wheel-labels">
        {#each options as option, index}
          <div class="pin-label-slot" style="--angle:{option.angle}deg;--i:{index}">
            <button
              type="button"
              class="pin-label"
              class:active={hovered === index}
              class:current={placement === option.placement}
              onfocus={() => (hovered = index)}
              onpointerenter={() => (hovered = index)}
              onclick={() => choose(index)}
            >
              {option.placement}
            </button>
          </div>
        {/each}
      </div>

      <button
        type="button"
        class="pin-wheel-hub"
        class:action={canClickThrough}
        aria-label={canClickThrough ? "Click through" : (placement ?? "Pin position")}
        onclick={() => {
          if (canClickThrough) onclickthrough();
          else onclose();
        }}
      >
        {#key activeLabel ?? (canClickThrough ? "Click through" : placement ?? "Pin")}
          <span class="hub-label">{activeLabel ?? (canClickThrough ? "Click through" : placement ?? "Pin")}</span>
        {/key}
        <span class="hub-hint">
          {activeLabel ? "Release to pin" : canClickThrough ? "Pass clicks through" : "Move to choose"}
        </span>
      </button>
    </div>
  </div>
{/if}
