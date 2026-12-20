<script lang="ts">
	// Modpack Edition: the mods the profile's modpacks mark optional, kept
	// apart from the required ones. Installed optional mods can be toggled and
	// removed like any other; the ones the user doesn't have stay listed with
	// an Add button, so it's always clear what the pack offers.
	import type {
		AvailableUpdate,
		ListItem,
		ModContextItem,
		OptionalMod,
		ProfileMod
	} from '$lib/types';
	import ReorderableList from '$lib/components/profile/ReorderableList.svelte';
	import Icon from '@iconify/svelte';
	import ProfileModListItem from './ProfileModListItem.svelte';
	import ProfileModListItemNoContext from './ProfileModListItemNoContext.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import { PersistedState } from '$lib/state/persisted-state.svelte';

	type Props = {
		items: ListItem[];
		onmove: (item: ListItem, fromIndex: number, toIndex: number) => void;
		reorderable: boolean;
		available: OptionalMod[];
		locked: boolean;
		contextItems: ModContextItem<ProfileMod>[];
		updates: Map<string, AvailableUpdate>;
		selectedUuid: string | null;
		ontoggle: (mod: ProfileMod, newState: boolean) => void;
		onselect: (mod: ProfileMod) => void;
		onadd: (mod: OptionalMod) => Promise<void>;
		/** Mods the packs' servers accept that aren't in the pack (or installed). */
		approved?: OptionalMod[];
		/** Accepted entries that couldn't be found on Thunderstore or Hexium. */
		approvedMissing?: string[];
	};

	let {
		items = $bindable(),
		onmove,
		reorderable,
		available,
		locked,
		contextItems,
		updates,
		selectedUuid,
		ontoggle,
		onselect,
		onadd,
		approved = [],
		approvedMissing = []
	}: Props = $props();

	let addingAll = $state(false);

	async function addAllApproved() {
		addingAll = true;
		try {
			for (const mod of approved) {
				await add(mod);
			}
		} finally {
			addingAll = false;
		}
	}

	// starts collapsed, so the required mods below get the room
	const expanded = new PersistedState('optionalModsOpen', false);

	let adding: Set<string> = $state(new Set());

	let installedCount = $derived(items.length);
	let total = $derived(installedCount + available.length);
	let shown = $derived(total + approved.length + approvedMissing.length);
	// the reorderable list needs a fixed height: tall enough for every row
	// (66px each, with a little slack) so it never scrolls itself and the
	// panel has the only scroll bar
	const ROW_HEIGHT = 66;
	let listHeight = $derived(`${installedCount * ROW_HEIGHT + 4}px`);

	async function add(mod: OptionalMod) {
		adding = new Set(adding).add(mod.data.uuid);
		try {
			await onadd(mod);
		} finally {
			const next = new Set(adding);
			next.delete(mod.data.uuid);
			adding = next;
		}
	}

	function asProfileMod(mod: OptionalMod): ProfileMod {
		return {
			enabled: true,
			configFile: null,
			alternateBackend: null,
			optional: false,
			data: mod.data
		};
	}
</script>

{#if shown > 0}
	<div
		class="border-primary-300 dark:border-primary-700 mt-1 mb-2 flex shrink-0 flex-col overflow-hidden rounded-lg border {expanded.current
			? 'max-h-[40%]'
			: ''}"
	>
		<button
			class="bg-primary-100 dark:bg-primary-800 hover:bg-primary-200 dark:hover:bg-primary-700 text-primary-800 flex w-full shrink-0 items-center gap-2 px-3 py-2 text-left dark:text-white"
			onclick={() => (expanded.current = !expanded.current)}
		>
			<Icon
				icon={expanded.current ? 'mdi:chevron-down' : 'mdi:chevron-right'}
				class="shrink-0 text-lg"
			/>
			<span class="font-semibold">Optional mods</span>
			<span class="text-primary-500 dark:text-primary-400 text-sm">
				{installedCount} of {total} installed{#if approved.length > 0}, {approved.length} more approved{/if}
			</span>
			<span
				class="text-primary-500 dark:text-primary-400 ml-2 hidden truncate text-xs italic opacity-80 md:block"
			>
				{#if expanded.current}
					Your modpack offers these but doesn't require them. Add or remove them any time.
				{:else}
					Expand to see the extra mods available with this modpack
				{/if}
			</span>
		</button>

		{#if expanded.current}
			<div class="overflow-y-auto py-1">
				{#if installedCount > 0}
					<ReorderableList bind:items {onmove} {reorderable} height={listHeight}>
						{#snippet mod({ mod, index })}
							<ProfileModListItem
								{mod}
								{index}
								{locked}
								{contextItems}
								update={updates.get(mod.data.uuid)}
								selected={selectedUuid === mod.data.uuid}
								ontoggle={(newState) => ontoggle(mod, newState)}
								onclick={() => onselect(mod)}
							/>
						{/snippet}
					</ReorderableList>
				{/if}

				{#each available as mod, i (mod.data.uuid)}
					<ProfileModListItemNoContext
						mod={asProfileMod(mod)}
						index={installedCount + i}
						class="cursor-default opacity-60 hover:opacity-100"
					>
						{#snippet trailing()}
							<Button
								color="accent"
								icon="mdi:plus"
								class="mr-1"
								disabled={locked}
								loading={adding.has(mod.data.uuid)}
								onclick={() => add(mod)}
								title="Install the version {mod.packName} uses"
							>
								Add
							</Button>
						{/snippet}
					</ProfileModListItemNoContext>
				{/each}

				<!-- Modpack Edition: what the server accepts beyond the pack -->
				{#if approved.length > 0 || approvedMissing.length > 0}
					<div
						class="border-primary-300 dark:border-primary-700 mt-1 flex items-center gap-2 border-t px-3 pt-2 pb-1"
					>
						<div class="min-w-0 grow">
							<div class="text-primary-800 font-semibold dark:text-white">
								Approved by the server
							</div>
							<div class="text-primary-500 dark:text-primary-400 text-xs italic">
								Not part of the pack, but the server allows them. Add any you like; they install at
								their newest version unless the pack names one.
							</div>
						</div>
						{#if approved.length > 1}
							<Button
								color="primary"
								icon="mdi:plus-box-multiple"
								disabled={locked}
								loading={addingAll}
								onclick={addAllApproved}
							>
								Add all
							</Button>
						{/if}
					</div>

					{#each approved as mod, i (mod.data.uuid)}
						<ProfileModListItemNoContext
							mod={asProfileMod(mod)}
							index={installedCount + available.length + i}
							class="cursor-default opacity-60 hover:opacity-100"
						>
							{#snippet trailing()}
								<Button
									color="accent"
									icon="mdi:plus"
									class="mr-1"
									disabled={locked || addingAll}
									loading={adding.has(mod.data.uuid)}
									onclick={() => add(mod)}
									title="Approved by {mod.packName}'s server"
								>
									Add
								</Button>
							{/snippet}
						</ProfileModListItemNoContext>
					{/each}

					{#if approvedMissing.length > 0}
						<div class="text-primary-500 dark:text-primary-400 px-3 py-1 text-xs">
							Not found on Thunderstore or Hexium: {approvedMissing.join(', ')}
						</div>
					{/if}
				{/if}
			</div>
		{/if}
	</div>
{/if}
