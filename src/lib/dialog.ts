// When a press on a dialog counts as a press on the backdrop behind it.

export interface Box {
	left: number;
	right: number;
	top: number;
	bottom: number;
}

/** Whether a point lies outside a dialog's box, which is where its backdrop is. */
export function outside(box: Box, x: number, y: number): boolean {
	return x < box.left || x > box.right || y < box.top || y > box.bottom;
}

/**
 * Whether a press and its release together are a click on the backdrop. Both must land there,
 * so text selected with a drag that ends outside the dialog never closes it.
 */
export function clickedAway(pressedOutside: boolean, releasedOutside: boolean): boolean {
	return pressedOutside && releasedOutside;
}
