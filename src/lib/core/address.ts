// Facts about a backend's address that the UI warns about.

const LOCAL_HOSTS = new Set(['localhost', '127.0.0.1', '[::1]']);

/** True for plain HTTP to another machine, where the key crosses the network unencrypted. */
export function isUnencrypted(address: string): boolean {
	let url: URL;
	try {
		url = new URL(address.trim());
	} catch {
		return false;
	}
	return url.protocol === 'http:' && !LOCAL_HOSTS.has(url.hostname);
}
