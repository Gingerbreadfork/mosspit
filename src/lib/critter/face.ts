// A bot's face as a standalone SVG file, for desktop notifications. It carries real colours,
// a transparent background and no ring, since it is drawn outside the app's styles.

import type { BotFaces, BotView } from '../core/index';
import { drawCritter, GRADIENT_ID, type Mood } from './draw';

/** The body radius the face is drawn at. */
const R = 32;
/** Tops and badges reach higher above the ball than anything reaches below it. */
const VIEW = { x: -50, y: -58, size: 100 };
const PIXELS = 96;

export function standaloneFace(look: string, mood: Mood): string {
	const body = drawCritter(look, R, mood, { ring: 'none' }).replaceAll(GRADIENT_ID, 'face');
	return (
		`<svg xmlns="http://www.w3.org/2000/svg" width="${PIXELS}" height="${PIXELS}" ` +
		`viewBox="${VIEW.x} ${VIEW.y} ${VIEW.size} ${VIEW.size}">${body}</svg>`
	);
}

/** Each bot's three notification faces. */
export function facesFor(bots: readonly BotView[]): BotFaces[] {
	return bots.map((bot) => ({
		bot: bot.id,
		needs: standaloneFace(bot.look, 'needs'),
		happy: standaloneFace(bot.look, 'happy'),
		error: standaloneFace(bot.look, 'error')
	}));
}

/** What the faces depend on, so they are drawn again only when it changes. */
export function facesKey(bots: readonly Pick<BotView, 'id' | 'look'>[]): string {
	return JSON.stringify(bots.map((bot) => [bot.id, bot.look]));
}
