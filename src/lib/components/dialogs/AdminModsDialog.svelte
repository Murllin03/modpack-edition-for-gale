<script lang="ts">
	// Modpack Edition: the admin-only mods a modpack lists (its manifest's
	// admin_mods), with where the profile stands on each, and a button to
	// install the missing ones at the pack's versions.
	import Dialog from '$lib/components/ui/Dialog.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Spinner from '$lib/components/ui/Spinner.svelte';
	import Icon from '@iconify/svelte';
	import * as api from '$lib/api';
	import { pushInfoToast } from '$lib/toast';
	import type { AdminMod, ProfileMod } from '$lib/types';

	type Props = {
		pack: ProfileMod | null;
		ondone: () => void;
	};

	let { pack = $bindable(), ondone }: Props = $props();

	let open = $state(false);
	let loading = $state(false);
	let installing = $state(false);
	let mods: AdminMod[] = $state([]);

	let toInstall = $derived(mods.filter((mod) => mod.needsInstall));

	$effect(() => {
		if (pack) {
			open = true;
			load(pack.data.uuid);
		}
	});

	$effect(() => {
		if (!open) pack = null;
	});

	async function load(uuid: string) {
		loading = true;
		mods = [];
		try {
			mods = await api.profile.admin.getAdminMods(uuid);
		} finally {
			loading = false;
		}
	}

	async function install() {
		if (!pack) return;
		const name = pack.data.name;
		installing = true;
		try {
			const count = await api.profile.admin.installAdminMods(pack.data.uuid);
			pushInfoToast({
				message: `Installed ${count} admin mod${count === 1 ? '' : 's'} from ${name}.`
			});
			open = false;
			ondone();
		} finally {
			installing = false;
		}
	}

	function status(mod: AdminMod) {
		if (!mod.found) return { icon: 'mdi:help-circle', text: 'Not found', color: 'text-red-400' };
		if (!mod.installedVersion)
			return {
				icon: 'mdi:download',
				text: `Will install ${mod.version}`,
				color: 'text-accent-400'
			};
		if (mod.needsInstall)
			return {
				icon: 'mdi:swap-horizontal',
				text: `${mod.installedVersion} → ${mod.version}`,
				color: 'text-yellow-400'
			};
		return {
			icon: 'mdi:check',
			text: `Installed ${mod.installedVersion}`,
			color: 'text-green-400'
		};
	}
</script>

<Dialog bind:open title="Admin mods for {pack?.data.name ?? 'this modpack'}">
	<p class="text-primary-300">
		Mods only the server's admins need, at the versions the pack lists. Players don't need them, so
		they aren't part of the pack. If you're not an admin, you can close this.
	</p>

	{#if loading}
		<div class="text-primary-300 mt-4 flex items-center gap-2"><Spinner /> Reading the pack...</div>
	{:else if mods.length === 0}
		<p class="text-primary-400 mt-4 italic">
			This version of the pack doesn't list any admin mods.
		</p>
	{:else}
		<div class="border-primary-600 mt-3 max-h-80 overflow-y-auto rounded-lg border">
			{#each mods as mod, i (`${mod.entry}-${i}`)}
				{@const s = status(mod)}
				<div class="flex items-center gap-3 px-3 py-1.5">
					<div class="min-w-0 grow">
						<div class="text-primary-100 truncate">{mod.name}</div>
						<div class="text-primary-400 truncate text-xs">{mod.entry}</div>
					</div>
					<div class="flex shrink-0 items-center gap-1 text-sm {s.color}">
						<Icon icon={s.icon} />
						{s.text}
					</div>
				</div>
			{/each}
		</div>
	{/if}

	<div class="mt-4 flex justify-end gap-2">
		<Button color="primary" onclick={() => (open = false)}>Close</Button>
		{#if toInstall.length > 0}
			<Button color="accent" icon="mdi:shield-account" loading={installing} onclick={install}>
				Install {toInstall.length}
			</Button>
		{/if}
	</div>
</Dialog>
