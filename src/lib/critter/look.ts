// The parts of a look as a person sees them: the names shown for each colour and top.

import type { Colour, Top } from './draw';

export { COLOURS, formatLook, parseLook, TOPS } from './draw';
export type { Colour, Look, Top } from './draw';

export const COLOUR_NAMES: Record<Colour, string> = {
	moss: 'Moss',
	willow: 'Willow',
	sage: 'Sage',
	pine: 'Pine',
	birch: 'Birch',
	heather: 'Heather',
	plum: 'Plum',
	bluebell: 'Bluebell'
};

export const TOP_NAMES: Record<Top, string> = {
	none: 'None',
	sprout: 'Sprout',
	twin: 'Twin',
	leaf: 'Leaf',
	grass: 'Grass',
	curl: 'Curl',
	bud: 'Bud',
	cap: 'Cap'
};
