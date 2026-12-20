<script lang="ts">
	import InputField from '$lib/components/ui/InputField.svelte';
	import FormField from '$lib/components/ui/FormField.svelte';
	import Checkbox from '$lib/components/ui/Checkbox.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import PathField from '$lib/components/ui/PathField.svelte';
	import Markdown from '$lib/components/ui/Markdown.svelte';
	import Link from '$lib/components/ui/Link.svelte';
	import Select from '$lib/components/ui/Select.svelte';
	import ApiKeyDialog from '$lib/components/dialogs/ApiKeyDialog.svelte';

	import * as api from '$lib/api';
	import {
		Backend,
		type InstalledPack,
		type ModpackArgs,
		type PackMod,
		type UploadSubmissionResult
	} from '$lib/types';
	import { open } from '@tauri-apps/plugin-dialog';

	import Dialog from '$lib/components/ui/Dialog.svelte';
	import FileTree from '$lib/components/ui/FileTree.svelte';
	import ResizableInputField from '$lib/components/ui/ResizableInputField.svelte';
	import { toHeaderCase } from 'js-convert-case';
	import Spinner from '$lib/components/ui/Spinner.svelte';
	import { SvelteMap } from 'svelte/reactivity';
	import profiles from '$lib/state/profile.svelte';
	import games from '$lib/state/game.svelte';
	import { apiKeyDialog } from '$lib/state/misc.svelte';
	import { m, modpack_button_export, modpack_includeFiles_title } from '$lib/paraglide/messages';
	import Info from '$lib/components/ui/Info.svelte';
	import { communityUrl } from '$lib/util';
	import { listen } from '@tauri-apps/api/event';

	const URL_PATTERN =
		'[Hh][Tt][Tt][Pp][Ss]?://(?:(?:[a-zA-Z\u00a1-\uffff0-9]+-?)*[a-zA-Z\u00a1-\uffff0-9]+)(?:.(?:[a-zA-Z\u00a1-\uffff0-9]+-?)*[a-zA-Z\u00a1-\uffff0-9]+)*(?:.(?:[a-zA-Z\u00a1-\uffff]{2,}))(?::d{2,5})?(?:/[^s]*)?';

	let name: string = $state('');
	let author: string = $state('');
	let selectedCategories: string[] = $state([]);
	let nsfw: boolean = $state(false);
	let description: string = $state('');
	let readme: string = $state('');
	let changelog: string = $state('');
	let versionNumber: string = $state('');
	let iconPath: string = $state('');
	let websiteUrl: string = $state('');
	let includeDisabled: boolean = $state(false);
	let hexiumExclusive: boolean = $state(false);
	let backend: Backend = $state(Backend.Thunderstore);

	let doneDialogOpen = $state(false);
	let uploadResult: UploadSubmissionResult = $state({});
	let loading: string | null = $state(null);

	// Modpack Edition: upload progress and the last upload's outcome, which
	// stays on the page until the next upload
	type UploadProgress = {
		stage: 'checking' | 'uploading' | 'finishing' | 'submitting';
		sent: number;
		total: number;
	};
	let uploadProgress: UploadProgress | null = $state(null);
	let uploadError: string | null = $state(null);
	let uploadDone: string | null = $state(null);

	const uploadStageText = {
		checking: 'Checking your API token can publish as this author...',
		uploading: 'Uploading',
		finishing: 'Finishing the upload...',
		submitting:
			'Waiting for the site to check and publish the pack. This can take a few minutes for a large pack...'
	};

	function megabytes(bytes: number) {
		return (bytes / 1_000_000).toFixed(1);
	}

	// Modpack Edition: mods players may leave out (`Owner-Name`, any case)
	let optionalMods: string[] = $state([]);
	let adminMods: string[] = $state([]);
	let packMods: PackMod[] = $state([]);
	let optionalSearch = $state('');

	// Modpack Edition: the manifest's `server` object (lists one mod per line)
	let serverName = $state('');
	let serverAddress = $state('');
	let serverDiscord = $state('');
	let allowedClientMods = $state('');
	let blockedClientMods = $state('');

	// Modpack Edition: other files at the top of the zip, and the installed
	// packs the page can be filled from
	let rootFiles: string[] = $state([]);
	let installedPacks: InstalledPack[] = $state([]);

	const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path;
	// where a file goes in the zip: files staged in the faq folder go under
	// faq/, which Hexium shows as the page's FAQ tab
	const zipName = (path: string) => {
		const parts = path.split(/[\\/]/);
		const name = parts.pop() ?? path;
		return parts.pop()?.toLowerCase() === 'faq' ? `faq/${name}` : name;
	};

	// disabled mods are kept in the profile but left out of the pack: for a
	// server admin, those are the extra mods players may add
	let disabledMods = $derived(packMods.filter((mod) => !mod.enabled).map((mod) => mod.fullName));

	function addToAllowed(names: string[]) {
		const lines = fromLines(allowedClientMods);
		const have = new Set(lines.map((line) => line.toLowerCase()));
		const added = names.filter((name) => !have.has(name.toLowerCase()));
		allowedClientMods = toLines([...lines, ...added]);
		return added.length;
	}

	function addDisabledToAllowed() {
		addToAllowed(disabledMods);
		saveArgs();
	}

	async function fillFrom(pack: InstalledPack) {
		name = pack.name;
		author = pack.author;
		if (pack.description) description = pack.description;
		websiteUrl = pack.websiteUrl;
		versionNumber = pack.nextVersion;
		if (pack.readme) readme = pack.readme;
		if (pack.changelog) setChangelog(pack.changelog);
		if (pack.iconPath) iconPath = pack.iconPath;
		optionalMods = [...pack.optionalMods];
		adminMods = [...(pack.adminMods ?? [])];
		serverName = pack.server.name;
		serverAddress = pack.server.address;
		serverDiscord = pack.server.discord;
		allowedClientMods = toLines(pack.server.allowedClientMods);
		blockedClientMods = toLines(pack.server.blockedClientMods);
		addToAllowed(disabledMods);
		// copies, so edits don't change the installed pack
		rootFiles = [
			...(await api.profile.export.stagePackFiles(pack.rootFiles)),
			...(await api.profile.export.stagePackFiles(pack.faqFiles ?? [], true))
		];
		saveArgs();
	}

	// adds files, replacing any listed file with the same name
	async function addRootFiles(faq = false) {
		const picked = await open({
			title: faq ? 'Add FAQ files (Markdown) to the pack' : 'Add files to the pack',
			multiple: true,
			filters: faq ? [{ name: 'Markdown', extensions: ['md', 'txt'] }] : undefined
		});
		if (!picked || picked.length === 0) return;

		const staged = await api.profile.export.stagePackFiles(picked, faq);
		const names = new Set(staged.map((path) => zipName(path).toLowerCase()));
		rootFiles = [...rootFiles.filter((path) => !names.has(zipName(path).toLowerCase())), ...staged];
		saveArgs();
	}

	const toLines = (list: string[] | undefined) => (list ?? []).join('\n');
	const fromLines = (text: string) =>
		text
			.split(/[\n,]/)
			.map((line) => line.trim())
			.filter((line) => line.length > 0);

	const isOptional = (mod: PackMod) =>
		optionalMods.some((name) => name.toLowerCase() === mod.fullName.toLowerCase());

	// the mods that go in the pack, like the export itself decides
	let packedMods = $derived(
		packMods
			.filter((mod) => includeDisabled || mod.enabled)
			.sort((a, b) => a.name.localeCompare(b.name))
	);

	let shownPackedMods = $derived.by(() => {
		const search = optionalSearch.toLowerCase();
		if (search.length === 0) return packedMods;

		return packedMods.filter(
			(mod) =>
				mod.name.toLowerCase().includes(search) || mod.fullName.toLowerCase().includes(search)
		);
	});

	let optionalCount = $derived(packedMods.filter(isOptional).length);

	const isAdmin = (mod: PackMod) =>
		adminMods.some((name) => name.toLowerCase() === mod.fullName.toLowerCase());
	let adminCount = $derived(packMods.filter(isAdmin).length);

	const without = (list: string[], mod: PackMod) =>
		list.filter((name) => name.toLowerCase() !== mod.fullName.toLowerCase());

	// a mod is optional or admin only, not both
	function setOptional(mod: PackMod, optional: boolean) {
		optionalMods = optional
			? [...without(optionalMods, mod), mod.fullName]
			: without(optionalMods, mod);
		if (optional) adminMods = without(adminMods, mod);
		saveArgs();
	}

	function setAdmin(mod: PackMod, admin: boolean) {
		adminMods = admin ? [...without(adminMods, mod), mod.fullName] : without(adminMods, mod);
		if (admin) optionalMods = without(optionalMods, mod);
		saveArgs();
	}

	let includeFiles = $state(new SvelteMap<string, boolean>());
	let includedFileCount = $state(0);
	let includedFilesSearch = $state('');

	let shownFileIncludes = $derived.by(() => {
		let fileNames: string[];

		if (includedFilesSearch.length === 0) {
			fileNames = Array.from(includeFiles.keys());
		} else {
			let lowerSearch = includedFilesSearch.toLowerCase();

			fileNames = Array.from(
				includeFiles
					.keys()
					.filter((path) => path.toLowerCase().replace('\\', '/').includes(lowerSearch))
			);
		}

		return fileNames.sort();
	});

	function countIncludedFiles(includeFiles?: SvelteMap<string, boolean>) {
		if (!includeFiles) return 0;

		let count = 0;
		for (let enabled of includeFiles.values()) {
			if (enabled) count++;
		}
		return count;
	}

	async function refresh() {
		loading = m.modpack_refresh_loading();

		let info = await api.profile.export.getPackArgs();
		let args = info.args;

		// Exclusive for Hexium if initial fetch already reports Hexium
		name = args.name;
		author = args.author;
		nsfw = args.nsfw;
		description = args.description;
		selectedCategories = args.categories;
		changelog = args.changelog;
		readme = args.readme;
		versionNumber = args.versionNumber;
		iconPath = args.iconPath;
		websiteUrl = args.websiteUrl;
		includeDisabled = args.includeDisabled;
		includeFiles = new SvelteMap(Object.entries(args.includeFileMap));
		backend = args.backend;
		optionalMods = args.optionalMods ?? [];
		adminMods = args.adminMods ?? [];
		serverName = args.server?.name ?? '';
		serverAddress = args.server?.address ?? '';
		serverDiscord = args.server?.discord ?? '';
		allowedClientMods = toLines(args.server?.allowedClientMods);
		blockedClientMods = toLines(args.server?.blockedClientMods);
		rootFiles = args.rootFiles ?? [];
		changelogHistory = [];
		packMods = info.mods;
		hexiumExclusive = info.hexiumExclusive;
		installedPacks = await api.profile.export.getInstalledPacks().catch(() => []);

		loading = null;
	}

	async function browseIcon() {
		let path = await open({
			defaultPath: iconPath.length > 0 ? iconPath : undefined,
			title: m.modpack_browseIcon_title(),
			filters: [{ name: m.modpack_browseIcon_filter(), extensions: ['png', 'jpg', 'jpeg', 'gif'] }]
		});

		if (path === null) return;
		iconPath = path;
		saveArgs();
	}

	// Modpack Edition: earlier changelogs, newest last, so Generate and Fill in
	// can be undone (they replace the text, which the text box can't undo)
	let changelogHistory: string[] = $state([]);

	function setChangelog(next: string) {
		if (next === changelog) return;
		changelogHistory = [...changelogHistory, changelog];
		changelog = next;
	}

	function undoChangelog() {
		const previous = changelogHistory.at(-1);
		if (previous === undefined) return;
		changelogHistory = changelogHistory.slice(0, -1);
		changelog = previous;
		saveArgs();
	}

	async function generateChangelog(all: boolean) {
		setChangelog(await api.profile.export.generateChangelog(args(), all));
		saveArgs();
	}

	async function exportToFile() {
		let dir = await open({
			title: m.modpack_exportToFile_title(),
			defaultPath: `${name}.zip`,
			directory: true
		});

		if (!dir) return;

		loading = m.modpack_exportToFile_loading();
		try {
			await api.profile.export.exportPack(dir, args());
		} finally {
			loading = null;
		}
	}

	async function uploadToThunderstore() {
		let hasToken = await api.thunderstore.hasToken(backend);

		if (!hasToken) {
			apiKeyDialog.open = true;
			apiKeyDialog.backend = backend;

			// wait until api key has been set
			await new Promise<void>((resolve) => {
				const interval = setInterval(() => {
					if (!apiKeyDialog.open) {
						clearInterval(interval);
						resolve();
					}
				}, 100);

				return () => clearInterval(interval);
			});

			hasToken = await api.thunderstore.hasToken(backend);

			if (!hasToken) return;
		}

		loading = m.modpack_uploadToServer_loading({ backend });
		uploadError = null;
		uploadDone = null;
		uploadProgress = null;
		const unlisten = await listen<UploadProgress>('modpack_upload_progress', (evt) => {
			uploadProgress = evt.payload;
		});

		try {
			uploadResult = await api.profile.export.uploadPack(args());
			uploadDone = `${author}-${name} ${versionNumber} was published to ${backend}.`;
			doneDialogOpen = true;
		} catch (err) {
			uploadError = typeof err === 'string' ? err : String(err);
		} finally {
			unlisten();
			uploadProgress = null;
			loading = null;
		}
	}

	function saveArgs() {
		// wait a tick to ensure the variables are updated
		setTimeout(() => {
			api.profile.export.setPackArgs(args());
		});
	}

	function args(): ModpackArgs {
		return {
			name,
			description,
			author,
			nsfw,
			readme,
			changelog,
			versionNumber,
			iconPath,
			websiteUrl,
			includeDisabled,
			includeFileMap: includeFiles,
			categories: selectedCategories,
			backend,
			optionalMods,
			adminMods,
			server: {
				name: serverName,
				address: serverAddress,
				discord: serverDiscord,
				allowedClientMods: fromLines(allowedClientMods),
				blockedClientMods: fromLines(blockedClientMods)
			},
			rootFiles
		};
	}

	let backendItems = $derived([
		{
			label: 'Thunderstore',
			value: Backend.Thunderstore,
			disabled: hexiumExclusive
		},
		{
			label: 'Hexium',
			value: Backend.Hexium
		}
	]);

	$effect(() => {
		profiles.activeId;
		refresh();
	});

	// some communities don't have a specific modpack category
	let modpackCategoryExists = $derived(
		games.categories.some((category) => category.slug === 'modpacks')
	);

	// make sure the modpacks category is always selected if it exists
	$effect(() => {
		if (
			modpackCategoryExists &&
			selectedCategories &&
			!selectedCategories.some((category) => category === 'modpacks')
		) {
			selectedCategories = ['modpacks', ...selectedCategories];
		}
	});

	$effect(() => {
		includedFileCount = countIncludedFiles(includeFiles);
	});
</script>

<div class="relative mx-auto flex w-full max-w-4xl flex-col gap-1.5 overflow-y-auto px-6 py-4">
	{#if loading}
		<div
			class="text-primary-700 dark:text-primary-200 absolute inset-0 flex items-center justify-center gap-2 text-lg"
		>
			{#if uploadProgress}
				<div class="flex w-full max-w-xl flex-col items-center gap-3 px-6">
					<div class="flex items-center gap-2">
						<Spinner />
						{loading}
					</div>
					<div class="bg-primary-800 h-3 w-full overflow-hidden rounded-full">
						<div
							class="bg-accent-500 h-full rounded-full transition-[width] duration-200"
							class:animate-pulse={uploadProgress.stage !== 'uploading'}
							style="width: {uploadProgress.total > 0
								? Math.round((uploadProgress.sent / uploadProgress.total) * 100)
								: 0}%"
						></div>
					</div>
					<div class="text-primary-300 text-center text-sm">
						{#if uploadProgress.stage === 'uploading'}
							{uploadStageText.uploading}
							{megabytes(uploadProgress.sent)} of {megabytes(uploadProgress.total)} MB ({uploadProgress.total >
							0
								? Math.round((uploadProgress.sent / uploadProgress.total) * 100)
								: 0}%)
						{:else}
							{uploadStageText[uploadProgress.stage]}
						{/if}
					</div>
				</div>
			{:else}
				<Spinner />
				{loading}
			{/if}
		</div>
	{:else}
		{#if installedPacks.length > 0}
			<!-- Modpack Edition: start the next release from an installed pack -->
			<div
				class="border-primary-500 bg-primary-800/40 text-primary-200 mb-2 rounded-lg border px-4 py-3"
			>
				<div class="text-primary-100 font-semibold">Updating a modpack?</div>
				<p class="text-sm">
					Fill in this page from a modpack installed in this profile: its name, description, readme,
					changelog, icon, optional mods, server details and any other files it ships. The version
					is set to the next one, and the profile's disabled mods are added to Allowed client mods.
				</p>
				<div class="mt-2 flex flex-wrap gap-2">
					{#each installedPacks as pack (pack.fullName)}
						<Button color="accent" icon="mdi:file-import" onclick={() => fillFrom(pack)}>
							Fill in from {pack.name.replace(/_/g, ' ')}
							{pack.version}
						</Button>
					{/each}
				</div>
			</div>
		{/if}

		<FormField
			label={m.modpack_name_title()}
			description={m.modpack_name_description({ backend })}
			required={true}
		>
			<InputField
				onchange={saveArgs}
				bind:value={name}
				placeholder={m.modpack_name_placeholder()}
				required={true}
				pattern="^[a-zA-Z0-9_]+$"
				class="w-full"
			/>
		</FormField>

		<FormField
			label={m.modpack_author_title()}
			description={m.modpack_author_description({ backend })}
			required
		>
			<InputField
				onchange={saveArgs}
				bind:value={author}
				placeholder={m.modpack_author_placeholder()}
				class="w-full"
				required
			/>
		</FormField>

		<FormField
			label={m.modpack_description_title()}
			description={m.modpack_description_description()}
			required
		>
			<InputField
				onchange={saveArgs}
				bind:value={description}
				placeholder={m.modpack_description_placeholder()}
				maxlength={250}
				class="w-full"
				required
			/>
		</FormField>

		<FormField
			label={m.modpack_categories_title()}
			description={m.modpack_categories_description()}
		>
			<Select
				items={games.categories.map((category) => ({
					label: category.name,
					value: category.slug
				}))}
				bind:value={selectedCategories}
				onValueChange={saveArgs}
				type="multiple"
				triggerClass="w-full"
			>
				{#snippet label()}
					{#if selectedCategories.length === 0}
						<span class="text-primary-500 dark:text-primary-400 truncate pl-2"
							>{m.modpack_categories_content()}</span
						>
					{:else}
						<div class="flex flex-wrap gap-1">
							{#each selectedCategories as category}
								<div
									class="text-primary-700 dark:bg-primary-800 dark:text-primary-200 bg-primary-200 rounded-md py-1 pr-1 pl-3 text-sm"
								>
									<span class="truncate overflow-hidden">{toHeaderCase(category)}</span>

									<button
										class="dark:hover:bg-primary-700 hover:bg-primary-300 ml-1 rounded-md px-1.5"
										onclick={(evt) => {
											evt.stopPropagation();
											selectedCategories = selectedCategories.filter((cat) => cat !== category);
										}}
									>
										x
									</button>
								</div>
							{/each}
						</div>
					{/if}
				{/snippet}
			</Select>
		</FormField>

		<FormField
			label={m.modpack_version_title()}
			description={m.modpack_version_description()}
			required
		>
			<InputField
				onchange={saveArgs}
				bind:value={versionNumber}
				placeholder={m.modpack_version_placeholder()}
				required={true}
				pattern="^\d+\.\d+\.\d+$"
				class="w-full"
			/>
		</FormField>

		<FormField label={m.modpack_website_title()} description={m.modpack_website_description()}>
			<InputField
				onchange={saveArgs}
				bind:value={websiteUrl}
				placeholder={m.modpack_website_placeholder()}
				pattern={URL_PATTERN}
				class="w-full"
			/>
		</FormField>

		<FormField label={m.modpack_icon_title()} description={m.modpack_icon_description()} required>
			<PathField icon="mdi:file-image" onclick={browseIcon} value={iconPath} />
		</FormField>

		<FormField
			label={m.modpack_readme_title()}
			description={m.modpack_readme_description()}
			required
		>
			<ResizableInputField
				onchange={saveArgs}
				bind:value={readme}
				placeholder={m.modpack_readme_placeholder()}
				mono={true}
			/>

			<details class="mt-1">
				<summary class="text-primary-600 dark:text-primary-300 cursor-pointer text-sm">
					{m.modpack_readme_preview()}
				</summary>
				<Markdown class="mt-1 px-4" source={readme} />
				<div class="dark:bg-primary-500 bg-primary-300 mt-4 h-0.5"></div>
			</details>
		</FormField>

		<FormField label={m.modpack_changeLog_title()} description={m.modpack_changeLog_description()}>
			<ResizableInputField
				onchange={saveArgs}
				bind:value={changelog}
				placeholder={m.modpack_changeLog_placeholder()}
				mono={true}
			/>

			<Button color="primary" onclick={() => generateChangelog(false)}>
				{m.modpack_changeLog_button_single({ versionNumber })}
			</Button>
			<Button color="primary" onclick={() => generateChangelog(true)}>
				{m.modpack_changeLog_button_all()}
			</Button>
			{#if changelogHistory.length > 0}
				<Button color="primary" icon="mdi:undo" onclick={undoChangelog}>
					Undo{changelogHistory.length > 1 ? ` (${changelogHistory.length})` : ''}
				</Button>
			{/if}

			<details class="mt-1">
				<summary class="text-primary-600 dark:text-primary-300 cursor-pointer text-sm"
					>{m.modpack_changeLog_preview()}</summary
				>
				<Markdown class="mt-1 px-4" source={changelog} />
				<div class="dark:bg-primary-500 bg-primary-300 mt-4 h-0.5"></div>
			</details>
		</FormField>

		<!-- Modpack Edition: the manifest's optional_dependencies -->
		<FormField
			label="Optional and admin mods ({optionalCount} optional, {adminCount} admin)"
			description="Optional: players may leave the mod out. It's still installed with the pack, but shown in its own section, where players can remove it; a removed one stays out when the pack updates. Other mod managers install them as usual. Admin: only the server's admins need it. It's left out of the pack and listed with its installed version; admins install these from the pack's right-click menu, Install admin mods. For mods that aren't in the pack but the server accepts, use Allowed client mods below."
		>
			<InputField bind:value={optionalSearch} class="mt-2 w-full" placeholder="Filter mods..." />
			<div
				class="text-primary-500 dark:text-primary-400 mt-2 flex justify-end gap-3 px-3 text-xs font-semibold"
			>
				<span class="w-14 text-center">Optional</span>
				<span class="w-14 text-center">Admin</span>
			</div>

			<div
				class="border-primary-300 dark:border-primary-600 mt-2 max-h-72 overflow-y-auto rounded-lg border"
			>
				{#each shownPackedMods as mod, index (`${mod.fullName}-${index}`)}
					<div
						class="hover:bg-primary-100 dark:hover:bg-primary-800 flex items-center gap-2 px-3 py-1.5"
					>
						<div class="min-w-0 grow">
							<div class="text-primary-800 dark:text-primary-100 truncate">{mod.name}</div>
							<div class="text-primary-500 dark:text-primary-400 truncate text-xs">
								{mod.fullName}
							</div>
						</div>

						<div class="flex w-14 justify-center">
							<Checkbox
								size="sm"
								checked={isOptional(mod)}
								onCheckedChange={(value) => setOptional(mod, value)}
							/>
						</div>
						<div class="flex w-14 justify-center">
							<Checkbox
								size="sm"
								checked={isAdmin(mod)}
								onCheckedChange={(value) => setAdmin(mod, value)}
							/>
						</div>
					</div>
				{:else}
					<div class="text-primary-500 dark:text-primary-400 px-3 py-2 text-sm">
						{packedMods.length === 0 ? 'No mods in this profile.' : 'No mods match.'}
					</div>
				{/each}
			</div>
		</FormField>

		<!-- Modpack Edition: the manifest's server object, for the Server page -->
		<FormField
			label="Server name"
			description="Shown on the Server page. Leave the server fields empty if the pack isn't for a particular server."
		>
			<InputField
				onchange={saveArgs}
				bind:value={serverName}
				placeholder="My Valheim Server"
				class="w-full"
			/>
		</FormField>

		<FormField
			label="Server address"
			description="The address players join with, as host:port. The Server page uses it to show whether the server is up, players online and the game version."
		>
			<InputField
				onchange={saveArgs}
				bind:value={serverAddress}
				placeholder="Server IP:Port"
				pattern="^[^\s:]+:\d+$"
				class="w-full"
			/>
		</FormField>

		<FormField label="Server Discord" description="An invite link shown on the Server page.">
			<InputField
				onchange={saveArgs}
				bind:value={serverDiscord}
				placeholder="https://discord.gg/your-invite"
				pattern={URL_PATTERN}
				class="w-full"
			/>
		</FormField>

		<FormField
			label="Allowed client mods"
			description="Mods that aren't in the pack but that players may add themselves, because the server accepts them (a minimap or UI mod, say). One Owner-Name per line, as on Thunderstore. Players who add a mod that's not on this list are warned before launch. For a mod that's in the pack but players may remove, tick it under Optional mods instead."
		>
			<ResizableInputField
				onchange={saveArgs}
				bind:value={allowedClientMods}
				placeholder="ModAuthor-ModName"
				mono={true}
			/>

			{#if disabledMods.length > 0}
				<Button color="primary" icon="mdi:playlist-plus" onclick={addDisabledToAllowed}>
					Add this profile's {disabledMods.length} disabled mod{disabledMods.length === 1
						? ''
						: 's'}
				</Button>
			{/if}
		</FormField>

		<FormField
			label="Blocked client mods"
			description="Mods the server refuses, one Owner-Name per line. Players who have one are warned before launch."
		>
			<ResizableInputField
				onchange={saveArgs}
				bind:value={blockedClientMods}
				placeholder="ModAuthor-ModName"
				mono={true}
			/>
		</FormField>

		<FormField
			label={m.modpack_includeFiles_title({ count: includedFileCount, size: includeFiles?.size })}
			description={m.modpack_includeFiles_description()}
		>
			<InputField
				bind:value={includedFilesSearch}
				class="mt-2 w-full"
				placeholder={m.modpack_includeFiles_placeholder()}
			/>

			<FileTree
				class="mt-2"
				title={m.modpack_includeFiles_list_title()}
				items={shownFileIncludes}
				maxHeight="md"
				getPath={(item) => item}
				get={(item) => includeFiles.get(item) ?? false}
				set={(item, value) => {
					includeFiles.set(item, value);
					includeFiles = includeFiles;
				}}
				setMany={(paths, value) => {
					for (const path of paths) includeFiles.set(path, value);
					includeFiles = includeFiles;
				}}
			/>
		</FormField>

		<FormField
			label="Other files in the pack ({rootFiles.length})"
			description="Written at the top of the zip, next to the manifest (a required.yml, say). Files shown as faq/… go in the zip's faq folder, which Hexium shows as the pack page's FAQ tab. Fill in from an installed pack brings over the files it has, and its FAQ entries if its Hexium page lists them. Open edits the pack's own copy, so the installed pack isn't changed; save it, and the next export uses your changes."
		>
			<div class="mt-1 flex flex-col gap-1">
				{#each rootFiles as file, i (`${file}-${i}`)}
					<div class="text-primary-200 flex items-center gap-2 font-mono text-sm">
						<span class="grow truncate" title={file}>{zipName(file)}</span>
						<Button
							color="primary"
							icon="mdi:open-in-new"
							onclick={() => api.profile.export.openPackFile(file)}
						>
							Open
						</Button>
						<Button
							color="primary"
							icon="mdi:close"
							onclick={() => {
								rootFiles = rootFiles.filter((other) => other !== file);
								saveArgs();
							}}
						>
							Remove
						</Button>
					</div>
				{/each}
			</div>
			<div class="mt-1 flex gap-2">
				<Button color="primary" icon="mdi:file-plus" onclick={() => addRootFiles()}
					>Add files</Button
				>
				<Button
					color="primary"
					icon="mdi:frequently-asked-questions"
					onclick={() => addRootFiles(true)}
				>
					Add FAQ files
				</Button>
			</div>
		</FormField>

		<div class="text-primary-700 dark:text-primary-200 mt-1 flex items-center">
			<span class="max-w-96 grow">{m.modpack_NSFW_title()}</span>

			<Checkbox onCheckedChange={saveArgs} bind:checked={nsfw} />
		</div>

		<div class="text-primary-700 dark:text-primary-200 flex items-center">
			<span class="max-w-96 grow">{m.modpack_disabled_title()}</span>

			<Checkbox onCheckedChange={saveArgs} bind:checked={includeDisabled} />
		</div>

		{#if games.activeBackends.length > 1}
			<div class="text-primary-700 dark:text-primary-200 flex items-center">
				<span class="max-w-96 grow">{m.modpack_upload_server()}</span>

				{#if hexiumExclusive}
					<Info>{m.modpack_upload_serverHexiumExclusive()}</Info>
				{/if}

				<Select type="single" triggerClass="grow" items={backendItems} bind:value={backend} />
			</div>
		{/if}

		{#if uploadError}
			<!-- Modpack Edition: the last upload's error stays until dismissed -->
			<div
				class="mt-3 flex items-start gap-3 rounded-lg border border-red-500 bg-red-900/30 px-4 py-3 text-red-200"
			>
				<div class="grow">
					<div class="font-semibold text-red-100">The upload failed</div>
					<div class="text-sm whitespace-pre-wrap">{uploadError}</div>
				</div>
				<Button color="primary" onclick={() => (uploadError = null)}>Dismiss</Button>
			</div>
		{:else if uploadDone}
			<div
				class="mt-3 flex items-start gap-3 rounded-lg border border-green-500 bg-green-900/30 px-4 py-3 text-green-200"
			>
				<div class="grow">
					<div class="font-semibold text-green-100">Upload finished</div>
					<div class="text-sm">
						{uploadDone}
						<Link href={communityUrl(backend, author, name)}>Open its page</Link>
					</div>
				</div>
				<Button color="primary" onclick={() => (uploadDone = null)}>Dismiss</Button>
			</div>
		{/if}

		<div class="mt-3 flex justify-end gap-2">
			<Button color="primary" icon="mdi:export" onclick={exportToFile}>
				{m.modpack_button_export()}
			</Button>
			<Button color="accent" icon="mdi:upload" onclick={uploadToThunderstore}>
				{m.modpack_button_publish({ backend })}
			</Button>
		</div>
	{/if}
</div>

<ApiKeyDialog />

<Dialog bind:open={doneDialogOpen} title={m.modpack_dialog_title()}>
	<p class="text-primary-600 dark:text-primary-300">
		{m.modpack_dialog_content_1({ name, versionNumber, backend })}
		<Link href={communityUrl(backend, author, name)}>
			{m.modpack_dialog_content_2()}
		</Link>
	</p>

	{#if uploadResult?.hidden}
		<p class="text-primary-800 dark:text-primary-200">
			{m.modpack_dialog_content_hidden({ backend })}
		</p>
	{/if}

	<div class="text-primary-500 dark:text-primary-400 mt-2 text-sm">
		{m.modpack_dialog_content_3()}
		<br />
		{m.modpack_dialog_content_4()}
	</div>
</Dialog>
