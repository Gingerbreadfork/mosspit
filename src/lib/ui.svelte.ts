import type { Density } from './core/index';

/** Face sizes in px for each density: the bot list, inline rows and headers, then cards and requests. */
export const FACE_SIZES: Record<Density, { list: number; row: number; large: number }> = {
	desk: { list: 44, row: 22, large: 32 },
	home: { list: 44, row: 44, large: 44 }
};

export const ui = $state<{ density: Density }>({ density: 'desk' });

export const faces = () => FACE_SIZES[ui.density];

