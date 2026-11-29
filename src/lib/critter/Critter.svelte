<script lang="ts" module>
	import { drawCritter, GRADIENT_ID, type Accessory, type Mood } from './draw';

	// Choosing a look draws many balls that are never shown again, so the oldest drawings are dropped.
	const CACHE_LIMIT = 400;
	const cache = new Map<string, string>();
	let copies = 0;

	function markup(name: string, r: number, mood: Mood, ring?: string, accessory?: Accessory, parts = false): string {
		const key = `${name}|${r}|${mood}|${ring ?? ''}|${accessory ?? ''}|${parts ? 'parts' : ''}`;
		let svg = cache.get(key);
		if (svg === undefined) {
			svg = drawCritter(name, r, mood, { ring, accessory, parts });
			if (cache.size >= CACHE_LIMIT) cache.delete(cache.keys().next().value!);
			cache.set(key, svg);
		}
		return svg;
	}
</script>

<script lang="ts">
	import { theme } from '$lib/theme.svelte';
	import { join } from './ticker';

	interface Props {
		/** The bot's look: a plain seed or a look with parts. */
		name: string;
		mood: Mood;
		/** Rendered width and height in px: 22 and 32 on Desk, 44 on Home. */
		size?: number;
		/** The waiting ring's colour. Left out, it follows the theme. */
		ring?: string;
		accessory?: Accessory;
		/** Spoken name; leave out when the surrounding text already names the bot. */
		label?: string;
		/** The bot this face shows. Given, the face plays the bot's gestures. */
		bot?: string;
		/** Keeps the face gently moving all the time. Only the bot list asks for this. */
		lively?: boolean;
	}

	let { name, mood, size = 22, ring, accessory, label, bot, lively = false }: Props = $props();

	const gradientId = `mb-${++copies}`;
	const r = $derived(Math.round(size * 0.4));
	const half = $derived(size / 2);
	const parts = $derived(bot !== undefined || lively);
	const svg = $derived(markup(name, r, mood, ring ?? (theme.ring || undefined), accessory, parts).replaceAll(GRADIENT_ID, gradientId));
	const has = $derived({
		'--lid': svg.includes('mb-eye'),
		'--gaze': svg.includes('mb-gaze'),
		'--top': svg.includes('mb-top'),
		'--ring': svg.includes('mb-ring')
	});

	let element = $state<SVGSVGElement>();

	// The face clock moves a face with parts, and any face that bobs or grinds.
	$effect(() => {
		const node = element;
		if (!node || !(parts || mood === 'thinking' || mood === 'grinding')) return;
		return join({
			id: bot,
			lively,
			size,
			mood: () => mood,
			has: (part) => has[part],
			centre: () => {
				const box = node.getBoundingClientRect();
				return { x: box.left + box.width / 2, y: box.top + box.height / 2 };
			},
			write: (property, value) => {
				if (property === 'transform') node.style.transform = value;
				else node.style.setProperty(property, value);
			}
		});
	});
</script>

<svg
	bind:this={element}
	class="critter {mood}"
	width={size}
	height={size}
	viewBox="{-half} {-half} {size} {size}"
	role={label ? 'img' : undefined}
	aria-label={label}
	aria-hidden={label ? undefined : 'true'}
>
	<!-- drawCritter emits SVG built only from numbers and fixed colours; the look picks and seeds the shapes and is never inserted. -->
	<g class="whole">{@html svg}</g>
</svg>

<style>
	.critter {
		overflow: visible;
		flex: none;
	}

	/*
	 * The face clock poses the parts through these properties, a step at a time. Each part turns
	 * and stretches about its own box: an eye about its middle, a top from its root.
	 */
	.critter :global(.mb-eye),
	.critter :global(.mb-top) {
		transform-box: fill-box;
	}

	.critter :global(.mb-eye) {
		transform-origin: 50% 55%;
		scale: var(--lid, none);
	}

	.critter :global(.mb-gaze) {
		translate: var(--gaze, none);
	}

	.critter :global(.mb-top) {
		transform-origin: 50% 100%;
		rotate: var(--top, none);
	}

	.critter :global(.mb-ring) {
		opacity: var(--ring, 1);
	}

	/* Short motions a change of mood sets off once. Everything else is posed by the face clock. */
	@media (prefers-reduced-motion: no-preference) {
		/* A small jump for a step that worked. */
		.pleased {
			animation: cheer 640ms var(--ease) 1;
		}

		/* A jolt of frustration as a tool call fails. */
		.grinding {
			animation: jolt 460ms var(--ease) 1;
		}

		.needs {
			animation: lift 0.6s var(--ease) 1;
		}

		.done {
			animation: lift 0.5s var(--ease) 1;
		}
	}

	@keyframes cheer {
		0%,
		100% {
			translate: 0 0;
			scale: 1 1;
		}
		18% {
			translate: 0 0;
			scale: 1.07 0.92;
		}
		48% {
			translate: 0 -4px;
			scale: 0.96 1.06;
		}
		78% {
			translate: 0 0;
			scale: 1.04 0.97;
		}
	}

	@keyframes jolt {
		0%,
		100% {
			rotate: 0deg;
		}
		20% {
			rotate: -7deg;
		}
		45% {
			rotate: 6deg;
		}
		70% {
			rotate: -4deg;
		}
	}

	@keyframes lift {
		0% {
			translate: 0 3px;
		}
		60% {
			translate: 0 -2px;
		}
		100% {
			translate: 0 0;
		}
	}
</style>
