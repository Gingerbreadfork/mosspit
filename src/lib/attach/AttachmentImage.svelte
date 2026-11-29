<script lang="ts">
	import type { Attachment } from '$lib/core/index';
	import { acquire, release } from './urls';

	interface Props {
		attachment: Attachment;
		/** The box it is drawn in, which is laid out before the image loads. */
		width: number;
		height: number;
		/** Waits to load until the box comes near the view. */
		lazy?: boolean;
		/** Fills the box, cropping, or fits inside it. */
		fit?: 'cover' | 'contain';
	}

	let { attachment, width, height, lazy = false, fit = 'cover' }: Props = $props();

	let box = $state<HTMLElement>();
	let src = $state<string | null>(null);
	let failed = $state(false);

	$effect(() => {
		const shown = attachment;
		const el = box;
		if (!el) return;
		let held = false;
		let gone = false;
		failed = false;
		const load = () => {
			if (held || gone) return;
			held = true;
			acquire(shown).then(
				(url) => {
					if (!gone) src = url;
				},
				() => {
					if (!gone) failed = true;
				}
			);
		};
		let observer: IntersectionObserver | undefined;
		if (lazy && typeof IntersectionObserver !== 'undefined') {
			observer = new IntersectionObserver(
				(entries) => {
					if (!entries.some((entry) => entry.isIntersecting)) return;
					observer?.disconnect();
					load();
				},
				{ rootMargin: '600px 0px' }
			);
			observer.observe(el);
		} else {
			load();
		}
		return () => {
			gone = true;
			observer?.disconnect();
			if (held) release(shown.id);
			src = null;
		};
	});
</script>

<span
	class="image {fit}"
	class:failed
	bind:this={box}
	style:width="{width}px"
	style:aspect-ratio="{width} / {height}"
>
	{#if src}
		<img {src} alt="" {width} {height} draggable="false" />
	{:else if failed}
		<span class="missing">Not available</span>
	{/if}
</span>

<style>
	/* The box keeps its shape before the image arrives, so nothing moves when it does. */
	.image {
		display: block;
		max-width: 100%;
		max-height: 100%;
		overflow: hidden;
		border-radius: var(--radius-m);
		background: var(--strip);
	}

	.image.contain {
		background: none;
	}

	img {
		display: block;
		width: 100%;
		height: 100%;
		object-fit: cover;
	}

	.contain img {
		object-fit: contain;
	}

	.missing {
		display: flex;
		align-items: center;
		justify-content: center;
		height: 100%;
		padding: 4px;
		color: var(--faint);
		font-size: var(--text-s);
		text-align: center;
	}
</style>
