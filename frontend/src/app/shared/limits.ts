/** The longest text the server stores, by what it is (`fits` in src/sync/repo.rs). The
 *  fields stop there: a synced entry over one would stay on this device. */
export const LIMITS = { title: 255, notes: 16_000, name: 255, unit: 32, barcode: 32 } as const;
