<script lang="ts">
	// Modpack Edition: the Server page. One card per modpack in the active
	// profile, all from the pack itself: its newest version is the one to be
	// on, its README's "Known issues" section and its CHANGELOG are shown, and
	// the `server` details in its manifest add the live status and the
	// client-mod rules.
	import * as api from '$lib/api';
	import type { Compat, PackServer, ServerStatus } from '$lib/api/serverStatus';
	import Button from '$lib/components/ui/Button.svelte';
	import Link from '$lib/components/ui/Link.svelte';
	import Markdown from '$lib/components/ui/Markdown.svelte';
	import * as serverChecks from '$lib/state/serverStatus.svelte';
	import profiles from '$lib/state/profile.svelte';
	import { pushInfoToast } from '$lib/toast';
	import Icon from '@iconify/svelte';
	import { untrack } from 'svelte';

	type LiveStatus =
		| { state: 'loading' }
		| { state: 'online'; status: ServerStatus }
		| { state: 'offline'; error: string };

	type Notes = { knownIssues: string | null; changelog: string | null };

	let packs: PackServer[] = $state([]);
	let loaded = $state(false);
	let loading = $state(false);

	let live: Record<string, LiveStatus> = $state({});
	let compat: Record<string, Compat | null> = $state({});
	let notes: Record<string, Notes> = $state({});
	let updating: string | null = $state(null);

	async function refresh() {
		loading = true;
		try {
			packs = await api.serverStatus.getPackServers();
		} catch {
			packs = [];
		} finally {
			loading = false;
			loaded = true;
		}

		for (const pack of packs) {
			refreshStatus(pack);
			refreshNotes(pack);
		}
		await refreshCompat();
	}

	async function refreshStatus(pack: PackServer) {
		const address = pack.server?.address;
		if (!address) return;

		live[pack.fullName] = { state: 'loading' };
		try {
			live[pack.fullName] = {
				state: 'online',
				status: await api.serverStatus.queryStatus(address)
			};
		} catch (err) {
			live[pack.fullName] = {
				state: 'offline',
				error: typeof err === 'string' ? err : "The server didn't answer."
			};
		}
	}

	async function refreshNotes(pack: PackServer) {
		// the newest version's README and CHANGELOG: what players should know now
		const id = {
			packageUuid: pack.packageUuid,
			versionUuid: pack.latestVersionUuid,
			backend: pack.backend
		};
		const [readme, changelog] = await Promise.all([
			api.thunderstore.getMarkdown(id, 'readme').catch(() => null),
			api.thunderstore.getMarkdown(id, 'changelog').catch(() => null)
		]);

		notes[pack.fullName] = {
			knownIssues: readme ? section(readme, /^known issues\b/i) : null,
			changelog: changelog?.trim() || null
		};
	}

	async function refreshCompat() {
		for (const pack of packs) {
			try {
				compat[pack.fullName] = await api.serverStatus.checkCompat(pack);
			} catch {
				compat[pack.fullName] = null;
			}
		}
	}

	/** The body of the first markdown heading matching `title`, up to the next
	 * heading of the same or a higher level. */
	function section(markdown: string, title: RegExp): string | null {
		const lines = markdown.split(/\r?\n/);
		const start = lines.findIndex((line) => {
			const match = line.match(/^(#{1,6})\s+(.*)$/);
			return match !== null && title.test(match[2].trim());
		});
		if (start === -1) return null;

		const level = lines[start].match(/^#+/)![0].length;
		let end = start + 1;
		while (end < lines.length) {
			const heading = lines[end].match(/^(#{1,6})\s/);
			if (heading && heading[1].length <= level) break;
			end++;
		}

		const body = lines
			.slice(start + 1, end)
			.join('\n')
			.trim();
		return body || null;
	}

	async function update(pack: PackServer) {
		updating = pack.fullName;
		try {
			if (await serverChecks.updatePack(pack)) {
				pushInfoToast({ message: `${pack.name} is now on ${pack.latestVersion}.` });
			}
			await refresh();
		} finally {
			updating = null;
		}
	}

	async function resync(pack: PackServer) {
		updating = pack.fullName;
		try {
			const changed = await serverChecks.resyncPack(pack);
			pushInfoToast({
				message: `Changed ${changed} mod${changed === 1 ? '' : 's'} to match ${pack.name}.`
			});
			await refresh();
		} finally {
			updating = null;
		}
	}

	async function copyAddress(address: string) {
		await navigator.clipboard.writeText(address);
		pushInfoToast({ message: 'Server address copied.' });
	}

	function formatDuration(secs: number) {
		const hours = Math.floor(secs / 3600);
		const minutes = Math.floor((secs % 3600) / 60);
		return hours > 0 ? `${hours} h ${minutes} m` : `${minutes} m`;
	}

	$effect(() => {
		profiles.active; // re-check when the profile changes
		untrack(() => refresh());
	});
</script>

<div class="flex grow flex-col overflow-y-auto px-6 py-4">
	<div class="mb-4 flex items-center gap-2">
		<h1 class="text-primary-800 mr-auto text-2xl font-bold dark:text-white">Server</h1>
		<Button color="primary" icon="mdi:refresh" {loading} onclick={refresh}>Refresh</Button>
	</div>

	{#if loaded && packs.length === 0}
		<p class="text-primary-500 dark:text-primary-400 mt-8 text-center">
			{profiles.active?.name ?? 'This profile'} has no modpack. Install your server's modpack to see its
			status, news and known issues here.
		</p>
	{/if}

	{#each packs as pack (pack.fullName)}
		{@const key = pack.fullName}
		{@const status = live[key]}
		{@const check = compat[key]}
		{@const note = notes[key]}
		{@const blocked = check?.extraMods.filter((mod) => mod.status === 'blocked') ?? []}
		{@const unlisted = check?.extraMods.filter((mod) => mod.status === 'unlisted') ?? []}
		{@const allowed = check?.extraMods.filter((mod) => mod.status === 'allowed') ?? []}

		<section
			class="border-primary-300 dark:border-primary-700 text-primary-700 dark:text-primary-300 mb-4 rounded-xl border p-4"
		>
			<!-- header: name, live status, actions -->
			<div class="flex flex-wrap items-center gap-x-3 gap-y-2">
				<div>
					<h2 class="text-primary-800 text-xl font-semibold dark:text-white">
						{pack.server?.name ?? pack.name}
					</h2>
					{#if pack.server?.name}
						<div class="text-primary-500 dark:text-primary-400 text-sm">{pack.name}</div>
					{/if}
				</div>

				{#if status?.state === 'loading'}
					<span class="text-sm"
						><Icon icon="ph:circle-notch" class="inline animate-spin" /> Checking…</span
					>
				{:else if status?.state === 'online'}
					<span class="flex items-center gap-1 text-sm">
						<span class="size-2.5 rounded-full bg-green-500"></span>
						Online · {status.status.players}/{status.status.maxPlayers} players · {status.status
							.pingMs} ms{status.status.gameVersion
							? ` · Valheim ${status.status.gameVersion}`
							: ''}
					</span>
				{:else if status?.state === 'offline'}
					<span class="flex items-center gap-1 text-sm" title={status.error}>
						<span class="size-2.5 rounded-full bg-red-500"></span>
						Not answering
					</span>
				{/if}

				<div class="ml-auto flex gap-2">
					{#if pack.server?.address}
						<Button
							color="primary"
							icon="mdi:content-copy"
							onclick={() => copyAddress(pack.server!.address!)}
						>
							{pack.server.address}
						</Button>
					{/if}
					{#if pack.server?.discord}
						<Link href={pack.server.discord} class="flex items-center gap-1 self-center">
							<Icon icon="ic:baseline-discord" class="text-xl" /> Discord
						</Link>
					{/if}
				</div>
			</div>

			<div class="mt-1 flex gap-4">
				<div class="min-w-0 grow">
					<!-- the active profile against this pack -->
					<h3 class="text-primary-800 mt-3 mb-1 font-semibold dark:text-white">
						Your profile: {profiles.active?.name}
					</h3>

					<div class="flex flex-col gap-1.5">
						{#if !serverChecks.isOutdated(pack)}
							<p class="text-green-700 dark:text-green-400">
								<Icon icon="mdi:check-circle" class="mr-1 inline" />
								{pack.name}
								{pack.installedVersion}, the newest version.
							</p>
						{:else}
							<div class="flex flex-wrap items-center gap-2">
								<p class="text-red-600 dark:text-red-400">
									<Icon icon="mdi:close-circle" class="mr-1 inline" />
									You have {pack.name}
									{pack.installedVersion}; the newest is {pack.latestVersion}.
								</p>
								<Button
									icon="mdi:arrow-up-circle"
									loading={updating === key}
									onclick={() => update(pack)}
								>
									Update to {pack.latestVersion}
								</Button>
							</div>
						{/if}

						{#if check && check.offPin.length > 0 && !serverChecks.isOutdated(pack)}
							<div class="flex flex-wrap items-center gap-2">
								<p class="text-red-600 dark:text-red-400">
									<Icon icon="mdi:close-circle" class="mr-1 inline" />
									{check.offPin.length === 1 ? "A mod isn't" : `${check.offPin.length} mods aren't`} at
									the version the modpack uses:
									<b>{check.offPin.map(serverChecks.describeOffPin).join(', ')}</b>
								</p>
								<Button icon="mdi:sync" loading={updating === key} onclick={() => resync(pack)}>
									Resync
								</Button>
							</div>
						{/if}

						{#if check && check.overridden.length > 0}
							<p class="text-primary-600 dark:text-primary-300">
								<Icon icon="mdi:information" class="mr-1 inline" />
								Another modpack in this profile comes first, so its versions are used where both include
								a mod:
								<b
									>{check.overridden
										.map(
											(mod) => `${mod.name} ${mod.used} (from ${mod.by}; this pack: ${mod.pinned})`
										)
										.join(', ')}</b
								>. Drag this pack to the top of the mod list to use its versions instead.
							</p>
						{/if}

						{#if pack.server && check}
							{#if blocked.length > 0}
								<p class="text-red-600 dark:text-red-400">
									<Icon icon="mdi:cancel" class="mr-1 inline" />
									The server refuses {blocked.length === 1 ? 'this mod' : 'these mods'}; disable
									{blocked.length === 1 ? 'it' : 'them'} before joining:
									<b>{blocked.map((mod) => mod.name).join(', ')}</b>
								</p>
							{/if}
							{#if unlisted.length > 0}
								<p class="text-yellow-700 dark:text-yellow-400">
									<Icon icon="mdi:alert" class="mr-1 inline" />
									Not in the modpack and not on the server's allowed list, so the server may refuse
									{unlisted.length === 1 ? 'it' : 'them'}:
									<b>{unlisted.map((mod) => mod.name).join(', ')}</b>
								</p>
							{/if}
							{#if allowed.length > 0}
								<p class="text-sm">
									<Icon icon="mdi:check" class="mr-1 inline" />
									Extra mods the server allows: {allowed.map((mod) => mod.name).join(', ')}
								</p>
							{/if}
							{#if blocked.length === 0 && unlisted.length === 0}
								<p class="text-sm">No extra mods the server would refuse.</p>
							{/if}
							{#if pack.server?.allowedClientMods.length}
								{@const installed = new Set(allowed.map((mod) => mod.fullName.toLowerCase()))}
								<details class="mt-1 text-sm">
									<summary class="cursor-pointer">
										Extra mods this server allows ({pack.server.allowedClientMods.length})
									</summary>
									<ul class="mt-1 ml-5 list-disc">
										{#each pack.server.allowedClientMods as name, i (`${name}-${i}`)}
											<li>
												<span class="font-mono">{name}</span>
												{#if installed.has(name.toLowerCase())}
													<span class="text-green-700 dark:text-green-400">(installed)</span>
												{/if}
											</li>
										{/each}
									</ul>
								</details>
							{/if}
						{:else if !pack.server}
							<p class="text-primary-500 dark:text-primary-400 text-sm">
								This modpack doesn't name its server yet, so there's no live status or check of
								extra mods.
							</p>
						{/if}
					</div>

					{#if note?.knownIssues}
						<h3 class="text-primary-800 mt-4 mb-1 font-semibold dark:text-white">Known issues</h3>
						<div class="bg-primary-100 dark:bg-primary-900/50 rounded-lg px-3 py-2">
							<Markdown source={note.knownIssues} />
						</div>
					{/if}

					{#if note?.changelog}
						<details class="mt-4" open>
							<summary class="text-primary-800 cursor-pointer font-semibold dark:text-white">
								What's new
							</summary>
							<div
								class="border-primary-200 dark:border-primary-700 mt-1 max-h-96 overflow-y-auto rounded-lg border px-3 py-2"
							>
								<Markdown source={note.changelog} />
							</div>
						</details>
					{/if}
				</div>

				{#if status?.state === 'online' && status.status.playerList}
					{@const list = status.status.playerList}
					<aside
						class="border-primary-200 dark:border-primary-700 mt-3 w-56 shrink-0 self-start rounded-lg border"
					>
						<div
							class="bg-primary-100 dark:bg-primary-800 text-primary-800 rounded-t-lg px-3 py-1.5 text-sm font-semibold dark:text-white"
						>
							Online now ({list.length})
						</div>
						{#if list.length === 0}
							<p class="px-3 py-2 text-sm">Nobody's on right now.</p>
						{:else}
							<ul class="max-h-64 overflow-y-auto py-1 text-sm">
								{#each [...list].sort((a, b) => b.onlineSecs - a.onlineSecs) as player, n}
									<li class="flex justify-between gap-2 px-3 py-0.5">
										<span class="truncate">{player.name || `Player ${n + 1}`}</span>
										<span class="text-primary-500 dark:text-primary-400 shrink-0"
											>{formatDuration(player.onlineSecs)}</span
										>
									</li>
								{/each}
							</ul>
							{#if list.every((player) => player.name === '')}
								<p
									class="text-primary-500 dark:text-primary-400 border-primary-200 dark:border-primary-700 border-t px-3 py-1.5 text-xs"
								>
									Valheim servers don't share player names, only how long each player has been on.
								</p>
							{/if}
						{/if}
					</aside>
				{/if}
			</div>
		</section>
	{/each}
</div>
