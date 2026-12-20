// Modpack Edition: a modpack's admin-only mods (its manifest's admin_mods).
import { invoke } from '$lib/invoke';
import type { AdminMod } from '$lib/types';

export const getAdminMods = (packUuid: string) =>
	invoke<AdminMod[]>('get_admin_mods', { packUuid });
export const installAdminMods = (packUuid: string) =>
	invoke<number>('install_admin_mods', { packUuid });
