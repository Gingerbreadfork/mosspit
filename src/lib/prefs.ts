// Display choices that are kept in localStorage.

export const PRICES_KEY = 'mosspit.show-prices';

/** Whether prices show. They do unless the person turned them off. */
export function readShowPrices(stored: string | null): boolean {
	return stored !== 'no';
}

export const REASONING_KEY = 'mosspit.show-reasoning';

/** Whether a model's reasoning shows above its reply. It does unless the person turned it off. */
export function readShowReasoning(stored: string | null): boolean {
	return stored !== 'no';
}
