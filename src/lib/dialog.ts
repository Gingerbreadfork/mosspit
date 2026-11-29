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

/**
 * Whether the element that gets focus back when a dialog closes should let it go. After a close
 * by pointer, the button that opened the dialog would otherwise sit there wearing a focus ring.
 * A field the person types in keeps its focus, and so does anything after a close by key.
 */
export function letsGoOfFocus(byPointer: boolean, tag: string, editable: boolean): boolean {
	if (!byPointer || editable) return false;
	return !['INPUT', 'TEXTAREA', 'SELECT', 'BODY'].includes(tag.toUpperCase());
}

