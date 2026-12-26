// web/src/lib/session.svelte.ts: the signed-in user and the instance config, as one rune object. It imports nothing
// but types, so a module that only reads the session (relations.ts, for the item link name table) needs none of
// me.svelte.ts's loading and stream code; me.svelte.ts fills it and re-exports it.
import type { InstanceConfig, Me } from '#lib/api/types.ts';

/** The signed-in user and the instance config. A mutable rune object: fields are assigned, the binding never is. */
export const session = $state<{ me: Me | null; config: InstanceConfig | null }>({ me: null, config: null });
