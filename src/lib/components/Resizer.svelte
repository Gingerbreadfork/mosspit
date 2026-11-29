<script lang="ts">
	interface Props {
		/** Width of the panel this handle resizes, in px. */
		width: number;
		min: number;
		max: number;
		/** The default width; dragging near it snaps to it. */
		home: number;
		/** Which edge of the window the panel sits against. */
		side: 'left' | 'right';
		label: string;
		/** CSS left position of the handle inside its positioned container. */
		at: string;
		onresize: (width: number) => void;
	}

	let { width, min, max, home, side, label, at, onresize }: Props = $props();

	const SNAP = 12;
	let dragging = $state(false);
	let start = { x: 0, width: 0 };

	$effect(() => {
		document.body.classList.toggle('resizing', dragging);
	});

	function clamp(w: number): number {
		const bounded = Math.min(max, Math.max(min, w));
		return Math.abs(bounded - home) <= SNAP ? home : Math.round(bounded);
	}

	function onpointerdown(event: PointerEvent) {
		if (event.button !== 0) return;
		event.preventDefault();
		(event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
		start = { x: event.clientX, width };
		dragging = true;
	}

	function onpointermove(event: PointerEvent) {
		if (!dragging) return;
		const dx = event.clientX - start.x;
		onresize(clamp(start.width + (side === 'left' ? dx : -dx)));
	}

	function onpointerup(event: PointerEvent) {
		dragging = false;
		(event.currentTarget as HTMLElement).releasePointerCapture(event.pointerId);
	}

	function onkeydown(event: KeyboardEvent) {
		const step = event.shiftKey ? 32 : 8;
		const grow = side === 'left' ? 'ArrowRight' : 'ArrowLeft';
		const shrink = side === 'left' ? 'ArrowLeft' : 'ArrowRight';
		let next: number | undefined;
		if (event.key === grow) next = width + step;
		else if (event.key === shrink) next = width - step;
		else if (event.key === 'Home') next = min;
		else if (event.key === 'End') next = max;
		else if (event.key === 'Enter') next = home;
		if (next === undefined) return;
		event.preventDefault();
		// Keys step through the default instead of snapping past it.
		const crossesHome = (width < home && next > home) || (width > home && next < home);
		onresize(crossesHome ? home : Math.min(max, Math.max(min, next)));
	}
</script>

<!-- A focusable separator is an interactive widget in ARIA, which the a11y checks don't know. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
<div
	class="handle {side}"
	class:dragging
	role="separator"
	aria-orientation="vertical"
	aria-label={label}
	aria-valuenow={width}
	aria-valuemin={min}
	aria-valuemax={max}
	tabindex="0"
	style:left={at}
	title="Drag to resize, double-click to reset"
	{onpointerdown}
	{onpointermove}
	{onpointerup}
	onpointercancel={onpointerup}
	ondblclick={() => onresize(home)}
	{onkeydown}
></div>

<style>
	.handle {
		position: absolute;
		top: 0;
		bottom: 0;
		width: 7px;
		margin-left: -3px;
		cursor: col-resize;
		z-index: 2;
		touch-action: none;
	}

	.handle::after {
		content: '';
		position: absolute;
		top: 0;
		bottom: 0;
		left: 3px;
		width: 1px;
		background: transparent;
		transition: background-color 120ms var(--ease);
	}

	.handle:hover::after,
	.handle.dragging::after,
	.handle:focus-visible::after {
		left: 2px;
		width: 3px;
		background: var(--live);
	}

	.handle:focus-visible {
		outline: none;
	}

	:global(body.resizing) {
		cursor: col-resize;
		user-select: none;
	}
</style>
