<script lang="ts">
	import * as api from '$lib/api';
	import DependantsDialog from '$lib/components/dialogs/DependantsDialog.svelte';
	import type {
		Mod,
		AvailableUpdate,
		Dependant,
		ModContextItem,
		SortBy,
		DependantWithVersion,
		ListItem,
		Backend,
		ProfileMod,
		ModId,
		OptionalMod,
		ProfileInfo
	} from '$lib/types';
	import {
		formatModName,
		isNonReleaseVersion,
		mapModContextItem,
		resolveModContextItems,
		shouldWarnForeignDownload
	} from '$lib/util';
	import Icon from '@iconify/svelte';
	import Dialog from '$lib/components/ui/Dialog.svelte';
	import ModCardList from '$lib/components/ui/ModCardList.svelte';
	import ProfileModListItem from '$lib/components/mod-list/ProfileModListItem.svelte';
	import UpdateAllBanner from '$lib/components/mod-list/UpdateAllBanner.svelte';
	import { emit } from '@tauri-apps/api/event';
	import { confirm } from '@tauri-apps/plugin-dialog';
	import ProfileLockedBanner from '$lib/components/mod-list/ProfileLockedBanner.svelte';
	import { defaultContextItems } from '$lib/context';
	import ModDetails from '$lib/components/mod-list/ModDetails.svelte';
	import ModListFilters from '$lib/components/mod-list/ModListFilters.svelte';
	import UnknownModsBanner from '$lib/components/mod-list/UnknownModsBanner.svelte';
	import profiles from '$lib/state/profile.svelte';
	import { profileQuery } from '$lib/state/misc.svelte';
	import { m } from '$lib/paraglide/messages';
	import ReorderableList from '$lib/components/profile/ReorderableList.svelte';
	import HelpCard from '$lib/components/ui/HelpCard.svelte';
	import config from '$lib/state/config.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import { untrack } from 'svelte';
	import ForeignDownloadDialog from '$lib/components/dialogs/ForeignDownloadDialog.svelte';
	import { pushInfoToast } from '$lib/toast';
	import * as modpackUpdates from '$lib/state/modpackRemovals.svelte';
	import OptionalModsPanel from '$lib/components/mod-list/OptionalModsPanel.svelte';
	import AdminModsDialog from '$lib/components/dialogs/AdminModsDialog.svelte';

	const sortOptions: SortBy[] = [
		'custom',
		'installDate',
		'lastUpdated',
		'newest',
		'diskSpace',
		'name',
		'author',
		'rating',
		'downloads'
	];

	const contextItems: ModContextItem<ProfileMod>[] = [
		{
			label: m.page_modContextItem_uninstall(),
			icon: 'mdi:delete',
			onclick: (mod) => uninstall(mod),
			showFor: (_, profileLocked) => !profileLocked
		},
		{
			label: m.page_modContextItem_changeVersion(),
			icon: 'mdi:edit',
			onclick: () => {},
			showFor: (mod, profileLocked) => mod.data.versions.length > 1 && !profileLocked,
			children: (mod) =>
				mod.data.versions
					.filter((version) => version.uuid != mod.data.versionUuid)
					.map((version) => ({
						label: version.name,
						onclick: () => changeModVersion(mod, { versionUuid: version.uuid })
					}))
		},
		{
			label: 'Change source',
			icon: 'mdi:web',
			onclick: () => {},
			showFor: (mod, profileLocked) => mod.alternateBackend !== null && !profileLocked,
			children: (mod) => {
				if (!mod.alternateBackend) return [];

				const { backend, latestVersion, latestVersionUuid } = mod.alternateBackend;

				return [
					{
						label: `${backend} (${latestVersion})`,
						onclick: () => changeModVersion(mod, { backend, versionUuid: latestVersionUuid })
					}
				];
			}
		},
		{
			label: 'Copy to',
			icon: 'mdi:content-copy',
			onclick: () => {},
			showFor: () => profiles.copyTargets.length > 0,
			children: () =>
				profiles.copyTargets.map((profile) => ({
					label: profile.name,
					onclick: (mod) => copyToProfile(mod, profile)
				}))
		},
		{
			label: 'Resync with modpack',
			icon: 'mdi:sync',
			onclick: resyncModpack,
			showFor: (mod, profileLocked) => isModpack(mod) && !profileLocked
		},
		{
			label: 'Install admin mods',
			icon: 'mdi:shield-account',
			onclick: (mod) => (adminDialogPack = mod),
			showFor: (mod, profileLocked) => isModpack(mod) && !profileLocked
		},
		{
			label: m.page_modContextItem_resumeUpdates(),
			icon: 'mdi:bell',
			onclick: resumeUpdates,
			showFor: (mod, profileLocked) => updates.get(mod.data.uuid)?.ignore === true && !profileLocked
		},
		{
			label: m.page_modContextItem_showDependants(),
			icon: 'mdi:source-branch',
			onclick: openDependants
		},
		{
			label: m.page_modContextItem_openFolder(),
			icon: 'mdi:folder',
			onclick: (mod) => api.profile.openModDir(mod.data.uuid)
		},
		{
			label: m.modDetails_editConfig(),
			icon: 'mdi:file-cog',
			showFor: (mod) => mod.configFile != null,
			onclick: (mod) => config.gotoModConfig(mod.configFile!)
		},
		...defaultContextItems.map((item) =>
			mapModContextItem<Mod, ProfileMod>(item, (mod) => mod.data)
		)
	];

	let mods: ProfileMod[] = $state([]);
	let items: ListItem[] = $state([]);
	let totalModCount = $state(0);
	let unknownMods: Dependant[] = $state([]);
	// Modpack Edition: optional modpack mods get their own section, so the
	// main list only holds required ones
	let optionalItems: ListItem[] = $state([]);
	let optionalAvailable: OptionalMod[] = $state([]);
	let approvedAvailable: OptionalMod[] = $state([]);
	let approvedMissing: string[] = $state([]);
	let adminDialogPack: ProfileMod | null = $state(null);
	// uuids of every listed mod in display order, optional ones included,
	// so reordering the main list can step over the optional mods it hides
	let fullOrder: string[] = [];
	let packOrder: string[] = $state([]);
	// map from package uuids to updates
	let updates: Map<string, AvailableUpdate> = $state(new Map());

	let selectedMod: ProfileMod | null = $state(null);

	let removeDependants: DependantsDialog;
	let disableDependants: DependantsDialog;
	let enableDependencies: DependantsDialog;

	let dependantsOpen = $state(false);
	let dependants: DependantWithVersion[] = $state([]);

	let activeMod: ProfileMod | null = $state(null);

	let hasRefreshed = $state(false);

	let refreshPromise: Promise<void> | null = $state(null);

	let foreignDownloadDialogOpen = $state(false);

	async function refresh() {
		if (refreshPromise !== null) {
			// make sure if this function is awaited while already refreshing, we wait until
			// the refresh is done before returning so the caller sees the fresh values
			await refreshPromise;
			return;
		}

		refreshPromise = (async () => {
			const result = await api.profile.query({ ...profileQuery.current, maxCount: null });

			const updateMap = new Map(
				result.updates.map((update) => [update.updatedId.packageUuid, update])
			);

			mods = result.mods;
			// modpacks always head the list, in priority order (the first one's
			// versions win where packs share a mod), whatever the sort
			const required = result.mods.filter((mod) => !mod.optional);
			const priority = result.modpackOrder ?? [];
			packOrder = priority;
			const rank = (mod: ProfileMod) => {
				const index = priority.indexOf(mod.data.uuid);
				return index === -1 ? priority.length : index;
			};
			items = [
				...required.filter((mod) => isModpack(mod)).sort((a, b) => rank(a) - rank(b)),
				...required.filter((mod) => !isModpack(mod))
			].map((mod) => ({ type: 'mod', mod }));
			optionalItems = result.mods
				.filter((mod) => mod.optional)
				.map((mod) => ({ type: 'mod', mod }));
			optionalAvailable = filterAvailable(result.optionalAvailable ?? []);
			approvedAvailable = filterAvailable(result.approvedAvailable ?? []);
			approvedMissing = result.approvedMissing ?? [];
			fullOrder = result.mods.map((mod) => mod.data.uuid);
			totalModCount = result.totalModCount;
			unknownMods = result.unknownMods;
			updates = updateMap;

			if (selectedMod !== null) {
				selectedMod = mods.find((mod) => mod.data.uuid === selectedMod!.data.uuid) ?? null;
			}

			hasRefreshed = true;
		})();

		await refreshPromise;
		refreshPromise = null;
	}

	async function toggleMod(mod: ProfileMod, newState: boolean) {
		mod.enabled = !mod.enabled;
		let response = await api.profile.toggleMod(mod.data.uuid);

		if (response.type == 'done') {
			refresh();
			return;
		}

		if (newState) {
			enableDependencies.openFor(mod.data, response.dependants);
		} else {
			disableDependants.openFor(mod.data, response.dependants);
		}
	}

	async function uninstall(mod: ProfileMod) {
		let response = await api.profile.removeMod(mod.data.uuid);

		if (response.type == 'done') {
			selectedMod = null;
		} else {
			removeDependants.openFor(mod.data, response.dependants);
		}
	}

	async function forceUninstall(...uuids: string[]) {
		await api.profile.forceRemoveMods(uuids);
		selectedMod = null;
	}

	async function openDependants(mod: ProfileMod) {
		dependants = (await api.profile.getDependants(mod.data.uuid)).map((d) => ({
			backend: mod.data.backend,
			...d
		}));

		activeMod = mod;
		dependantsOpen = true;
	}

	async function changeModVersion(
		mod: ProfileMod,
		opts: { versionUuid?: string; backend?: Backend }
	) {
		const changed = await modpackUpdates.changeModVersion({
			packageUuid: mod.data.uuid,
			versionUuid: opts.versionUuid ?? mod.data.versionUuid,
			backend: opts.backend ?? mod.data.backend
		});
		if (changed) await refresh();
	}

	// Modpack Edition: the first pack in priority order is the main one; nested
	// packs (inside another pack) get no label
	function packRole(mod: ProfileMod): 'main' | 'sub' | undefined {
		const index = packOrder.indexOf(mod.data.uuid);
		if (index === -1) return undefined;
		return index === 0 ? 'main' : 'sub';
	}

	function isModpack(mod: ProfileMod) {
		return mod.data.categories?.some((c) => c === 'Modpacks' || c === 'Modpack') ?? false;
	}

	async function copyToProfile(mod: ProfileMod, target: ProfileInfo) {
		const name = formatModName(mod.data.name);
		let result = await api.profile.copyMod(mod.data.uuid, target.id, false);

		if (result.type === 'exists') {
			if (result.same) {
				pushInfoToast({ message: `${target.name} already has ${name} ${result.version}.` });
				return;
			}

			const theirs = result.version ? ` (version ${result.version})` : '';
			const ours = mod.data.version ? ` with version ${mod.data.version}` : '';
			const confirmed = await confirm(
				`${target.name} already has ${name}${theirs}. Replace it${ours}?`
			);
			if (!confirmed) return;

			result = await api.profile.copyMod(mod.data.uuid, target.id, true);
		}

		if (result.type === 'done') {
			pushInfoToast({ message: `Copied ${name} to ${target.name}.` });
		}
	}

	async function resyncModpack(mod: ProfileMod) {
		const changed = await api.profile.update.resyncModpack(mod.data.uuid);
		pushInfoToast({
			message:
				changed === 0
					? `All mods already match ${mod.data.name}.`
					: `Changed ${changed} mod${changed === 1 ? '' : 's'} to match ${mod.data.name}.`
		});
		await refresh();
	}

	async function updateModToLatest(mod: ProfileMod) {
		const updated = await modpackUpdates.updateMods([mod.data.uuid], false);
		if (updated) await refresh();
	}

	async function resumeUpdates(mod: ProfileMod) {
		const update = updates.get(mod.data.uuid);
		if (!update) return;

		await api.profile.update.resume(update.updatedId);
		await refresh();
		pushInfoToast({
			message: m.page_modContextItem_resumeUpdates_message({ name: mod.data.name })
		});
	}

	function filterAvailable(available: OptionalMod[]) {
		const term = profileQuery.current.searchTerm.trim().toLowerCase();
		if (term === '') return available;

		return available.filter(
			(mod) =>
				mod.data.name.toLowerCase().includes(term) ||
				(mod.data.author?.toLowerCase().includes(term) ?? false)
		);
	}

	async function addOptional(mod: OptionalMod) {
		await api.profile.install.mod({
			packageUuid: mod.data.uuid,
			versionUuid: mod.data.versionUuid,
			backend: mod.data.backend
		});
		await refresh();
	}

	function selectMod(mod: ProfileMod) {
		if (selectedMod?.data.uuid === mod.data.uuid) {
			selectedMod = null;
		} else {
			selectedMod = mod;
		}
	}

	const onmove = (item: ListItem, fromIndex: number, toIndex: number) =>
		moveIn(items, item, fromIndex, toIndex);
	const onmoveOptional = (item: ListItem, fromIndex: number, toIndex: number) =>
		moveIn(optionalItems, item, fromIndex, toIndex);

	async function moveIn(list: ListItem[], item: ListItem, fromIndex: number, toIndex: number) {
		if (item.type !== 'mod') return;

		// packs head the list in priority order, so a dragged pack may change the main one
		if (packOrder.includes(item.mod.data.uuid)) {
			packOrder = list.flatMap((entry) =>
				entry.type === 'mod' && packOrder.includes(entry.mod.data.uuid) ? [entry.mod.data.uuid] : []
			);
		}

		// `list` (already rearranged) shows only some of the mods, in its own
		// order, so measure the move in the profile's order: the mod takes the
		// place of the neighbour it passed
		const uuid = item.mod.data.uuid;
		const passed = list[toIndex + (toIndex > fromIndex ? -1 : 1)];
		const from = fullOrder.indexOf(uuid);
		const to = passed?.type === 'mod' ? fullOrder.indexOf(passed.mod.data.uuid) : -1;

		let delta = from !== -1 && to !== -1 ? to - from : toIndex - fromIndex;
		if (from !== -1 && to !== -1) {
			fullOrder.splice(from, 1);
			fullOrder.splice(to, 0, uuid);
		}

		if (profileQuery.current.sortOrder === 'descending') {
			delta *= -1; // list is reversed
		}

		await emit('reorder_mod', { uuid: item.mod.data.uuid, delta });
	}

	$effect(() => {
		profiles.active;
		// read all fields of profileQuery.current to trigger the effect when any of them change
		JSON.stringify(profileQuery.current);
		untrack(() => refresh());
	});

	let reorderable = $derived(
		profileQuery.current.sortBy === 'custom' &&
			profileQuery.current.searchTerm === '' &&
			profileQuery.current.excludeCategories.length === 0 &&
			profileQuery.current.includeCategories.length === 0 &&
			profileQuery.current.includeDeprecated &&
			profileQuery.current.includeNsfw &&
			profileQuery.current.includeDisabled
	);

	let locked = $derived(profiles.activeLocked);
</script>

<div class="flex grow overflow-hidden">
	<div class="flex w-[60%] grow flex-col overflow-hidden px-4 pt-4">
		<ModListFilters {sortOptions} bind:queryArgs={profileQuery.current} />

		{#if locked}
			<ProfileLockedBanner class="mb-1" />
		{:else}
			<UpdateAllBanner updates={updates.values().toArray()} />
		{/if}

		{#if unknownMods.length > 0 && !locked}
			<UnknownModsBanner
				mods={unknownMods}
				onUninstall={() => forceUninstall(...unknownMods.map((uuid) => uuid.uuid))}
			/>
		{/if}

		{#if mods.length === 0 && optionalAvailable.length === 0 && approvedAvailable.length === 0 && hasRefreshed}
			{#if totalModCount === 0}
				<HelpCard icon="ph:ghost" title={m.page_modList_noMods_1()}>
					<a
						href="/browse"
						class="text-accent-600 hover:text-accent-700 dark:text-accent-400 dark:hover:text-accent-300 hover:underline"
						><Icon
							icon="mdi:store-search"
							class="mr-0.5 ml-1  inline"
							inline
						/>{m.page_modList_noMods_2()}</a
					>
				</HelpCard>
			{:else}
				<HelpCard class="mt-4" title={m.page_modList_noResults_1()} icon="mdi:magnify">
					{m.page_modList_noResults_2()}
				</HelpCard>
			{/if}
		{:else}
			<!-- Modpack Edition: above the list, so it's seen without scrolling -->
			<OptionalModsPanel
				bind:items={optionalItems}
				onmove={onmoveOptional}
				{reorderable}
				available={optionalAvailable}
				{locked}
				{contextItems}
				{updates}
				selectedUuid={selectedMod?.data.uuid ?? null}
				ontoggle={toggleMod}
				onselect={selectMod}
				onadd={addOptional}
				approved={approvedAvailable}
				{approvedMissing}
			/>

			<ReorderableList bind:items {onmove} {reorderable} group={isModpack}>
				{#snippet mod({ mod, index })}
					<ProfileModListItem
						{mod}
						{index}
						{locked}
						{contextItems}
						update={updates.get(mod.data.uuid)}
						packRole={packRole(mod)}
						selected={selectedMod?.data.uuid === mod.data.uuid}
						ontoggle={(newState) => toggleMod(mod, newState)}
						onclick={() => selectMod(mod)}
					/>
				{/snippet}
			</ReorderableList>
		{/if}
	</div>

	{#if selectedMod}
		{@const update = updates.get(selectedMod.data.uuid)}

		<ModDetails
			mod={selectedMod.data}
			contextItems={resolveModContextItems(contextItems, selectedMod, locked)}
			onclose={() => (selectedMod = null)}
		>
			{#if update && !locked}
				{@const isPrerelease = isNonReleaseVersion(update?.new)}

				<Button
					color={isPrerelease ? 'primary' : 'accent'}
					icon={isPrerelease ? 'mdi:flask-outline' : 'mdi:arrow-up-circle'}
					size="lg"
					class="mt-2"
					onclick={async () => {
						const prefs = await api.prefs.get();
						if (shouldWarnForeignDownload(update.updatedId, prefs)) {
							foreignDownloadDialogOpen = true;
						} else {
							updateModToLatest(selectedMod!);
						}
					}}
				>
					{m.page_modDetails_button({ version: update.new })}
				</Button>
			{/if}
		</ModDetails>
	{/if}
</div>

<Dialog
	title={m.page_dialog_title({ name: activeMod?.data.name ?? m.unknown() })}
	bind:open={dependantsOpen}
>
	<div class="text-primary-600 dark:text-primary-300 mt-4 text-center">
		{#if dependants.length === 0}
			{m.page_dialog_noDependants()}
		{:else}
			<ModCardList mods={dependants} showVersion={false}>
				{#snippet cardChildren({ mod })}
					{#if mod.preferredVersion}
						<div class="text-primary-500 dark:text-primary-400">
							Preferred Version: {mod.preferredVersion}
						</div>
					{/if}
				{/snippet}
			</ModCardList>
		{/if}
	</div>
</Dialog>

<DependantsDialog
	bind:this={removeDependants}
	title={m.page_dependantsDialog_uninstall_title()}
	verb={m.page_dependantsDialog_uninstall_verb()}
	description={m.page_dependantsDialog_uninstall_description()}
	commandName="remove_mod"
	onExecute={() => {
		selectedMod = null;
	}}
	onCancel={refresh}
/>

<DependantsDialog
	bind:this={disableDependants}
	title={m.page_dependantsDialog_disable_title()}
	verb={m.page_dependantsDialog_disable_verb()}
	description={m.page_dependantsDialog_disable_description()}
	commandName="toggle_mod"
	onCancel={refresh}
/>

<DependantsDialog
	bind:this={enableDependencies}
	title={m.page_dependantsDialog_enable_title()}
	verb={m.page_dependantsDialog_enable_verb()}
	description={m.page_dependantsDialog_enable_description()}
	commandName="toggle_mod"
	onCancel={refresh}
	positive
/>

<AdminModsDialog bind:pack={adminDialogPack} ondone={refresh} />

<ForeignDownloadDialog
	bind:open={foreignDownloadDialogOpen}
	onConfirm={() => updateModToLatest(selectedMod!)}
/>
