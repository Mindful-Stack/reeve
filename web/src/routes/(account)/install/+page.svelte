<!-- web/src/routes/(account)/install/+page.svelte: how to install the `reeve` CLI from this instance (kb/ADR-0033), and
     which way a person or an AI agent on their own computer connects: the CLI, never MCP. The instance's own guide,
     `/cli/README.md`, says the same for agents that cannot run this page. -->
<script lang="ts">
	import { page } from '$app/state';
	import { session } from '#lib/me.svelte.ts';
	import PageHeader from '#lib/ui/PageHeader.svelte';

	// The URL people use to reach this instance; the scripts and the CLI use the same one. The lines are pasted into a
	// shell, so they are shown only for a host of letters, digits, hyphens and dots or an IP literal, as the server
	// itself accepts for the scripts (`cli_dist::check_host`).
	const origin = $derived(page.url.origin);
	const plainHost = $derived(/^https?:\/\/([A-Za-z0-9.-]+|\[[0-9A-Fa-f:.]+\])(:\d+)?$/.test(origin));
	// Plain http is served only to loopback, and then never through a proxy, as `reeve update` prints it.
	const unix = $derived(
		page.url.protocol === 'http:'
			? `curl -q --noproxy '*' -fsS ${origin}/cli/install.sh | sh`
			: `curl -q --proto '=https' --tlsv1.2 -fsS ${origin}/cli/install.sh | sh`
	);
	const windows = $derived(
		`[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12; irm ${origin}/cli/install.ps1 | iex`
	);
	const login = $derived(`reeve auth login --url ${origin}`);

	let copied = $state<string | null>(null);
	async function copy(text: string) {
		try {
			await navigator.clipboard.writeText(text);
			copied = text;
		} catch {
			copied = null;
		}
	}
</script>

<svelte:head><title>Install the CLI · Reeve</title></svelte:head>

{#snippet line(text: string, label: string)}
	<div class="line">
		<pre><code>{text}</code></pre>
		<button type="button" aria-label="Copy {label}" onclick={() => copy(text)}>{copied === text ? 'Copied' : 'Copy'}</button>
	</div>
{/snippet}

<PageHeader title="Install the CLI" />

<p>
	<code>reeve</code> is Reeve's command-line tool. Use it in a terminal, and give it to AI agents on your computer
	(Claude Code, Cursor, Codex): they work with Reeve through it.
</p>

{#if !session.config}
	<p class="muted">Loading…</p>
{:else if !session.config.cli_offered || !plainHost}
	<p role="status">This instance does not serve the CLI. Ask your admin how to install it.</p>
{:else}
	<h2>1. Install</h2>
	<p>Linux and macOS, in a terminal:</p>
	{@render line(unix, 'the Linux and macOS install command')}
	<p>Windows, in PowerShell:</p>
	{@render line(windows, 'the Windows install command')}
	<p class="muted">The installer says where it put <code>reeve</code>. Run <code>reeve update</code> when it says a newer build is available.</p>

	<h2>2. Sign in</h2>
	<p><strong>Yourself, in a terminal:</strong> run this, then create the token it sends you to and paste it back.</p>
	{@render line(login, 'the sign-in command')}
	<p>
		<strong>An AI agent on your computer:</strong> create a token of the kind <em>automation</em> on the
		<a href="/tokens">Tokens</a> page, and put it in the agent's environment as <code>REEVE_TOKEN</code>, with
		<code>REEVE_URL={origin}</code>. In Claude Code that is the <code>"env"</code> block of
		<code>~/.claude/settings.json</code>; restart it afterwards. Do not paste the token into a chat. The agent's changes
		are recorded as yours, made through automation, and you can revoke the token at any time.
	</p>
	<p>
		Or tell the agent to read <a href="/cli/README.md" rel="external" target="_blank">{origin}/cli/README.md</a>: it says all of this, for agents.
	</p>
{/if}

<h2>Agents on your computer use the CLI, not MCP</h2>
<p>
	Do not add <code>{origin}/mcp</code> as an MCP server in Claude Code, Cursor or another tool on your computer: Reeve
	refuses them, and no admin setting changes that. MCP is for hosted chat apps, such as a custom connector in claude.ai,
	the Claude apps or ChatGPT; you approve those in the browser, and they show up under Connected apps on the Tokens page.
</p>

<style>
	.line {
		display: flex;
		gap: 0.5rem;
		align-items: flex-start;
	}
	pre {
		flex: 1;
		min-width: 0;
		margin: 0;
		overflow-x: auto;
		padding: 0.5rem;
		border-radius: 4px;
		background: var(--lighter-background);
	}
	h2 {
		margin-top: 1.5rem;
	}
</style>
