<script lang="ts" module>
	import { drawCritter, drawLayers, GRADIENT_ID, type Accessory, type Layers, type Mood } from './draw';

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

	const layerCache = new Map<string, Layers>();

	/** A face drawn as the pieces that move on their own. */
	function layered(name: string, r: number, mood: Mood, ring?: string, accessory?: Accessory): Layers {
		const key = `${name}|${r}|${mood}|${ring ?? ''}|${accessory ?? ''}`;
		let layers = layerCache.get(key);
		if (layers === undefined) {
			layers = drawLayers(name, r, mood, { ring, accessory });
			if (layerCache.size >= CACHE_LIMIT) layerCache.delete(layerCache.keys().next().value!);
			layerCache.set(key, layers);
		}
		return layers;
	}

	/** Moods that move a face that is not alive all the time: a bob, a push, or a moment as they begin. */
	const MOVES = new Set<Mood>(['thinking', 'grinding', 'pleased', 'needs', 'done']);
</script>

<script lang="ts">
	import { untrack } from 'svelte';
	import { motion } from '$lib/motion.svelte';
	import { theme } from '$lib/theme.svelte';
	import { joinStage } from './smooth';
	import type { StageFace } from './stage';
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

	// A bot's row is a new object whenever any bot changes. These change only when its own look or id does.
	const look = $derived(name);
	const id = $derived(bot);

	const gradientId = `mb-${++copies}`;
	const r = $derived(Math.round(size * 0.4));
	const half = $derived(size / 2);
	const parts = $derived(bot !== undefined || lively);
	const ringColour = $derived(ring ?? (theme.ring || undefined));
	const smooth = $derived(motion.choice !== 'steps');
	const svg = $derived(smooth ? '' : markup(look, r, mood, ringColour, accessory, parts).replaceAll(GRADIENT_ID, gradientId));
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
		if (smooth || !node || !(parts || mood === 'thinking' || mood === 'grinding')) return;
		return join({
			id,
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

	// In the smooth ways, a face with parts is drawn as stacked pieces. Any other face is one piece.
	const pieces = $derived.by((): Layers | null => {
		if (!smooth) return null;
		if (parts) {
			const l = layered(look, r, mood, ringColour, accessory);
			return { ...l, body: l.body.replaceAll(GRADIENT_ID, gradientId) };
		}
		const body = markup(look, r, mood, ringColour, accessory).replaceAll(GRADIENT_ID, gradientId);
		return { body, eyes: null, top: null, ring: null, eyeLine: null, topRoot: null };
	});
	const foot = $derived(`${half}px ${half + size * 0.4}px`);
	const at = (p: { x: number; y: number } | null) => (p ? `${half + p.x}px ${half + p.y}px` : undefined);

	let root = $state<HTMLElement>();
	let lift = $state<HTMLElement>();
	let act = $state<HTMLElement>();
	let loop = $state<HTMLElement>();
	let gaze = $state<HTMLElement>();
	let eyes = $state<SVGSVGElement>();
	let swayer = $state<HTMLElement>();
	let top = $state<SVGSVGElement>();
	let ringer = $state<SVGSVGElement>();

	let staged: ReturnType<typeof joinStage> | undefined;

	// The smooth stage moves a face with parts and any face whose mood moves it.
	$effect(() => {
		const node = root;
		const face: StageFace | null =
			pieces && node && act && loop && (parts || MOVES.has(mood))
				? {
						id,
						lively,
						mood,
						tilt: pieces.eyeLine?.tilt ?? 0,
						layers: {
							lift: lively ? lift : undefined,
							act,
							loop,
							gaze: pieces.eyes ? gaze : undefined,
							eyes: pieces.eyes ? eyes : undefined,
							sway: pieces.top ? swayer : undefined,
							top: pieces.top ? top : undefined,
							ring: pieces.ring ? ringer : undefined
						},
						centre: () => {
							const box = node.getBoundingClientRect();
							return { x: box.left + box.width / 2, y: box.top + box.height / 2 };
						}
					}
				: null;
		untrack(() => {
			if (face && staged) staged.update(face);
			else if (face) staged = joinStage(face);
			else if (staged) {
				staged.leave();
				staged = undefined;
			}
		});
	});

	$effect(() => () => {
		staged?.leave();
		staged = undefined;
	});
</script>

{#if pieces}
	<span
		bind:this={root}
		class="critter smooth"
		class:live={parts}
		style:width="{size}px"
		style:height="{size}px"
		role={label ? 'img' : undefined}
		aria-label={label}
		aria-hidden={label ? undefined : 'true'}
	>
		<span class="layer" bind:this={lift} style:transform-origin={foot}>
			<span class="layer" bind:this={act} style:transform-origin={foot}>
				<span class="layer loop" bind:this={loop} style:transform-origin={foot}>
					<!-- drawCritter and drawLayers emit SVG built only from numbers and fixed colours; the look is never inserted. -->
					<svg class="piece" width={size} height={size} viewBox="{-half} {-half} {size} {size}">{@html pieces.body}</svg>
					{#if pieces.eyes}
						<span class="layer gaze" bind:this={gaze}>
							<svg class="piece eyes" bind:this={eyes} style:transform-origin={at(pieces.eyeLine)} width={size} height={size} viewBox="{-half} {-half} {size} {size}"
								>{@html pieces.eyes}</svg
							>
						</span>
					{/if}
					{#if pieces.top}
						<span class="layer sway" bind:this={swayer} style:transform-origin={at(pieces.topRoot)}>
							<svg class="piece top" bind:this={top} style:transform-origin={at(pieces.topRoot)} width={size} height={size} viewBox="{-half} {-half} {size} {size}"
								>{@html pieces.top}</svg
							>
						</span>
					{/if}
					{#if pieces.ring}
						<svg class="piece ring" bind:this={ringer} width={size} height={size} viewBox="{-half} {-half} {size} {size}">{@html pieces.ring}</svg>
					{/if}
				</span>
			</span>
		</span>
	</span>
{:else}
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
{/if}

<style>
	.critter {
		overflow: visible;
		flex: none;
	}

	/* The smooth face: pieces stacked exactly over one another inside the layers that move them. */
	.smooth {
		display: inline-block;
		position: relative;
	}

	.layer,
	.piece {
		position: absolute;
		inset: 0;
		display: block;
	}

	.piece {
		overflow: visible;
	}

	/* Each layer that moves on its own is drawn once and then only moved or faded. */
	.live .loop,
	.live .gaze,
	.live .eyes,
	.live .sway,
	.live .top {
		will-change: transform;
	}

	.live .ring {
		will-change: opacity;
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
