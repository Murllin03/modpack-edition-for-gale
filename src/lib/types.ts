export type ConfigValueType<T extends string, C> = { type: T; content: C };

export type ConfigValue =
	| ConfigValueType<'bool', boolean>
	| ConfigValueType<'string', string>
	| ConfigValueType<'int', ConfigNum>
	| ConfigValueType<'float', ConfigNum>
	| ConfigValueType<'enum', { index: number; options: string[] }>
	| ConfigValueType<'flags', { indicies: number[]; options: string[] }>;

export type ConfigEntry = {
	name: string;
	description: string | null;
	default: ConfigValue | null;
	value: ConfigValue;
};

export type ConfigSection = {
	name: string;
	entries: ConfigEntry[];
};

export type ConfigFileData = {
	displayName: string;
	relativePath: string;
	sections: ConfigSection[];
	metadata: ConfigFileMetadata | null;
};

export type ConfigFileMetadata = {
	modName: string;
	modVersion: string;
};

export type ConfigNum = {
	value: number;
	range: ConfigRange | null;
};

export type ConfigRange = {
	start: number;
	end: number;
};

export type ConfigFileType<T extends string, C = {}> = { type: T } & C;

export type BaseConfigFile = { relativePath: string; displayName: string | null };

export type ConfigFile = BaseConfigFile &
	(
		| ConfigFileType<'ok', ConfigFileData>
		| ConfigFileType<'err', { error: string }>
		| ConfigFileType<'unsupported'>
	);

export type ProfileInfo = {
	id: number;
	name: string;
	modCount: number;
	sync: SyncProfileInfo | null;
	customArgs: string;
	missing: boolean;
};

export type SyncProfileInfo = {
	id: string;
	owner: SyncUser;
	syncedAt: string;
	updatedAt: string;
	missing: boolean;
	preserveExtras: boolean;
};

export type ListedSyncProfile = {
	id: string;
	name: string;
	community: string;
	createdAt: string;
	updatedAt: string;
};

export type SyncUser = {
	discordId: string;
	name: string;
	displayName: string;
	avatar: string | null;
};

export type ManagedGameInfo = {
	profiles: ProfileInfo[];
	activeId: number;
};

export type GameInfo = {
	active: Game;
	lastUpdated: string;
	all: Game[];
	favorites: string[];
};

export enum Backend {
	Thunderstore = 'Thunderstore',
	Hexium = 'Hexium'
}

export type Mod = {
	name: string;
	description: string | null;
	categories: string[] | null;
	version: string | null;
	author: string | null;
	rating: number | null;
	downloads: number | null;
	fileSize: number;
	websiteUrl: string | null;
	donateUrl: string | null;
	dependencies: string[] | null;
	suggestions: string[] | null;
	isPinned: boolean;
	isDeprecated: boolean;
	containsNsfw: boolean;
	uuid: string;
	versionUuid: string;
	lastUpdated: string | null;
	versions: ModVersion[];
	type: ModType;
	icon: string | null;
	backend: Backend;
};

export type DeduplicatedMod<T> = {
	thunderstore: T | null;
	hexium: T | null;
};

export type BrowsedMod = {
	isInstalled: boolean;
	data: DeduplicatedMod<Mod>;
};

export type ProfileMod = {
	enabled: boolean;
	configFile: string | null;
	alternateBackend: AlternateBackendInfo | null;
	/** Modpack Edition: an installed modpack marks this mod optional. */
	optional?: boolean;
	data: Mod;
};

export type AlternateBackendInfo = {
	backend: Backend;
	latestVersion: string;
	latestVersionUuid: string;
};

export type ModVersion = {
	name: string;
	uuid: string;
};

export enum ModType {
	Local = 'local',
	Remote = 'remote'
}

export type SortBy =
	| 'newest'
	| 'name'
	| 'author'
	| 'lastUpdated'
	| 'downloads'
	| 'rating'
	| 'installDate'
	| 'custom'
	| 'diskSpace';

export type SortOrder = 'ascending' | 'descending';

export type QueryModsArgs = {
	searchTerm: string;
	includeCategories: string[];
	excludeCategories: string[];
	includeNsfw: boolean;
	includeDeprecated: boolean;
	includeDisabled: boolean;
	includeEnabled: boolean;
	sortBy: SortBy;
	sortOrder: SortOrder;
	maxCount: number | null;
};

export type QueryModsArgsWithoutMax = Omit<QueryModsArgs, 'maxCount'>;

export type ConfigEntryId = {
	file: { relativePath: string };
	section: ConfigSection;
	entry: ConfigEntry;
};

export type Dependant = {
	fullName: string;
	uuid: string;
	backend: Backend;
};

export type DependantWithVersion = {
	fullName: string;
	preferredVersion: string | null;
	backend: Backend;
};

export type ModId = {
	packageUuid: string;
	versionUuid: string;
	backend: Backend;
};

export type ModActionResponse =
	| { type: 'done' }
	| { type: 'hasDependants'; dependants: Dependant[] };

export type InstallTask = 'download' | 'extract' | 'install';

export type InstallEvent =
	| { type: 'show' }
	| { type: 'hide'; reason: 'done' | 'error' | 'cancelled' }
	| { type: 'addCount'; mods: number; bytes: number }
	| { type: 'addProgress'; mods: number; bytes: number }
	| { type: 'setTask'; name: string; task: InstallTask };

export type FetchEvent =
	| { type: 'start'; backend: Backend }
	| { type: 'progress'; backend: Backend; mods: number }
	| { type: 'done'; backend: Backend };

export type ModpackArgs = {
	name: string;
	description: string;
	author: string;
	categories: string[];
	nsfw: boolean;
	readme: string;
	changelog: string;
	versionNumber: string;
	iconPath: string;
	websiteUrl: string;
	includeDisabled: boolean;
	includeFileMap: Map<string, boolean>;
	backend: Backend;
	/** Modpack Edition: `Owner-Name` of packed mods players may leave out. */
	optionalMods: string[];
	/** Modpack Edition: written to the manifest as `server`; empty fields are left out. */
	server: PackServerArgs;
	/** Modpack Edition: other files written at the top of the zip (paths on disk). */
	rootFiles: string[];
	/** Modpack Edition: `Owner-Name` of mods only the pack's admins need. */
	adminMods?: string[];
};

/** Modpack Edition: one of a modpack's admin-only mods. */
export type AdminMod = {
	entry: string;
	name: string;
	version: string | null;
	installedVersion: string | null;
	found: boolean;
	needsInstall: boolean;
};

/** Modpack Edition: what the export page can take from an installed modpack. */
export type InstalledPack = {
	fullName: string;
	name: string;
	author: string;
	version: string;
	nextVersion: string;
	description: string;
	websiteUrl: string;
	readme: string;
	changelog: string;
	iconPath: string | null;
	optionalMods: string[];
	adminMods: string[];
	server: PackServerArgs;
	rootFiles: string[];
	/** Of rootFiles, the ones the pack's Hexium page lists in its FAQ tab. */
	faqFiles: string[];
};

export type PackServerArgs = {
	name: string;
	address: string;
	discord: string;
	allowedClientMods: string[];
	blockedClientMods: string[];
};

/** Modpack Edition: one of the profile's mods, for marking it optional. */
export type PackMod = {
	/** `Owner-Name` */
	fullName: string;
	name: string;
	enabled: boolean;
};

export type ModpackInfo = {
	args: ModpackArgs;
	hexiumExclusive: boolean;
	mods: PackMod[];
};

export type ExportFile = {
	path: string;
	size: number;
	included: boolean;
};

export type ExportResult<T = {}> =
	| ({ type: 'success' } & T)
	| ({ type: 'tooLarge' } & { size: number });

export type ExportCodeResult = ExportResult<{ code: string; backend: Backend }>;
export type SyncCreateResult = ExportResult<{ id: string }>;
export type SyncPushResult = SyncCreateResult;

export type DedicatedServerInfo = {
	platforms: Platform[];
	defaultPort: number;
};

export type ServerLocation = 'local' | 'remote';
export type RemoteAuthentication = 'password' | 'privateKey' | 'agent';
export type RemoteProtocol = 'sftp' | 'ftp';

export type ValheimServerSettings = {
	type: 'valheim';
	serverName: string;
	world: string;
	port: number;
	publicServer: boolean;
	crossplay: boolean;
};

export type GameServerSettings = ValheimServerSettings;

export type LocalServerSettings = {
	game: GameServerSettings;
	extraArgs: string;
};

export type RemoteServerSettings = {
	protocol: RemoteProtocol;
	host: string;
	port: number;
	username: string;
	serverDirectory: string;
	authentication: RemoteAuthentication;
	privateKeyPath: string;
	trustedHostKey: string | null;
	trustedInvalidCertificateHost: string | null;
};

export type ProfileServerSettings = {
	location: ServerLocation;
	local: LocalServerSettings;
	remote: RemoteServerSettings;
};

export type RemoteConnectionTestResult =
	| { status: 'connected'; encrypted: boolean }
	| { status: 'hostKeyUntrusted'; fingerprint: string }
	| { status: 'certificateUntrusted' };

export type RemoteDeploymentResult =
	| { status: 'hostKeyUntrusted'; fingerprint: string }
	| { status: 'certificateUntrusted' }
	| {
			status: 'deployed';
			uploadedFiles: number;
			uploadedBytes: number;
			removedFiles: number;
			unchangedFiles: number;
			skippedClientOnlyMods: string[];
			cleanupWarnings: string[];
	  };

export type RemoteDeploymentSelection = {
	uploadFiles: string[];
	removeFiles: string[];
};

export type RemoteDeploymentPreviewResult =
	| { status: 'hostKeyUntrusted'; fingerprint: string }
	| { status: 'certificateUntrusted' }
	| {
			status: 'preview';
			uploadFiles: string[];
			uploadFileSizes: Record<string, number>;
			removeFiles: string[];
			preservedFiles: number;
			unchangedFiles: number;
			skippedClientOnlyMods: string[];
	  };

export type RemoteDeploymentProgress = {
	completed: number;
	total: number;
	path: string;
	operation: 'upload' | 'remove';
};

export type DedicatedServerStatus =
	| { state: 'stopped' }
	| {
			state: 'running';
			profileId: number;
			gameSlug: string;
			pid: number;
			serverDir: string;
	  };

export type Game = {
	name: string;
	slug: string;
	platforms: Platform[];
	favorite: boolean;
	modLoader: ModLoader;
	popular: boolean;
	backends: Backend[];
	dedicatedServer: DedicatedServerInfo | null;
};

export enum ModLoader {
	BepInEx = 'BepInEx',
	MelonLoader = 'MelonLoader',
	Northstar = 'Northstar',
	GDWeave = 'GDWeave',
	ReturnOfModding = 'ReturnOfModding',
	BepisLoader = 'BepisLoader',
	Shimloader = 'Shimloader',
	Lovely = 'Lovely'
}

export type PackageCategory = {
	name: string;
	slug: string;
};

export type FiltersResponse = {
	results: PackageCategory[];
};

export type LaunchMode =
	| { type: 'launcher'; content?: undefined }
	| { type: 'direct'; content: { instances: number; intervalSecs: number } };

export type AvailableUpdate = {
	fullName: string;
	ignore: boolean;
	isCrossBackend: boolean;
	updatedId: ModId;
	old: string;
	new: string;
};

export type ProfileQuery = {
	mods: ProfileMod[];
	totalModCount: number;
	unknownMods: Dependant[];
	updates: AvailableUpdate[];
	/** Modpack Edition: optional modpack mods that aren't installed. */
	optionalAvailable?: OptionalMod[];
	/** Modpack Edition: mods the packs' servers accept that aren't installed. */
	approvedAvailable?: OptionalMod[];
	/** Modpack Edition: accepted entries not found on Thunderstore or Hexium. */
	approvedMissing?: string[];
	/** Modpack Edition: installed modpacks (uuids) in priority order: where
	 * several include a mod, the first one's version is used. */
	modpackOrder?: string[];
};

/** Modpack Edition: an optional modpack mod, at the version the pack pins. */
export type OptionalMod = {
	packName: string;
	data: Mod;
};

export type ImportData =
	| ({ type: 'legacy' } & LegacyImportData)
	| ({ type: 'sync' } & SyncImportData);

export type LegacyImportData = {
	manifest: ProfileManifest;
	path: string;
	deleteAfterImport: boolean;
	missingMods: string[];
};

export type SyncImportData = {
	manifest: ProfileManifest;
	id: string;
	created_at: string;
	updated_at: string;
	owner: SyncUser;
};

type ProfileManifest = {
	profileName: string;
	mods: ProfileManifestMod[];
	community: string | null;
	ignoredUpdates: string[];
};

type ProfileManifestMod = {
	name: string;
	enabled: string;
	version: {
		major: number;
		minor: number;
		patch: number;
	};
	source: Backend;
};

export type R2ImportData = {
	path: string;
	profiles: string[];
	include: boolean[];
};

export type ImportOptions = {
	config?: ImportConfigOption;
	merge?: boolean;
};

export enum ImportConfigOption {
	All = 'All',
	Safe = 'Safe',
	None = 'None'
}

export type UploadSubmissionResult = {
	hidden?: boolean;
};

export type Prefs = {
	dataDir: string;
	cacheDir: string;
	fetchModsAutomatically: boolean;
	pullBeforeLaunch: boolean;
	zoomFactor: number;
	language: string;
	gamePrefs: Map<string, GamePrefs>;
	backendSkipConfirm: boolean;
};

export enum Backends {
	All = 'All',
	Thunderstore = 'Thunderstore',
	Hexium = 'Hexium'
}

export type GamePrefs = {
	dirOverride: string | null;
	customArgs: string;
	launchMode: LaunchMode;
	platform: Platform | null;
	showSteamLaunchOptions: boolean;
	backend: Backends;
};

export type Platform = 'steam' | 'epicGames' | 'oculus' | 'origin' | 'xboxStore';

/** Modpack Edition: the outcome of copying a mod to another profile. */
export type CopyModResult =
	| { type: 'done' }
	| { type: 'cancelled' }
	| { type: 'exists'; version: string | null; same: boolean };

export type ContextItem = {
	label: string;
	icon?: string;
	onclick: () => void;
	children?: ContextItem[];
};

export type ModContextItem<T = Mod> = {
	label: string;
	icon?: string;
	showFor?: (mod: T, locked: boolean) => boolean;
	onclick: (mod: T) => void;
	children?: (mod: T) => ModContextItem<T>[];
};

export type Zoom = { factor: number } | { delta: number };

export type MarkdownType = 'readme' | 'changelog';

export interface LaunchOption {
	arguments: string;
	type: string | null;
	description: string | null;
}
export type MissingProfileAction = { type: 'locate'; newPath: string } | { type: 'delete' };

export type Folder = {
	id: string;
	children: ListItem[];
};

export type ListItem =
	| {
			type: 'mod';
			mod: ProfileMod;
	  }
	| {
			type: 'folder';
			folder: Folder;
	  };

export type RgbaColor = [number, number, number, number];

/** A mod a modpack update would remove because the new pack version no longer includes it. */
export type DroppedMod = {
	uuid: string;
	name: string;
	version: string;
};
