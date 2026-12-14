// @vitest-environment jsdom
// The install page: the install and sign-in lines carry this instance's own address while it serves the CLI; without
// it, the page says to ask an admin. Either way it says that agents on your computer use the CLI, not MCP.
import { flushSync, mount, unmount } from 'svelte';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { InstanceConfig } from '#lib/api/types.ts';
import { config } from '#lib/test/fixtures.ts';
import Page from './+page.svelte';

const state = vi.hoisted(() => ({ config: null as InstanceConfig | null, url: 'https://reeve.example.com/install' }));
vi.mock('$app/state', () => ({
	page: {
		get url() {
			return new URL(state.url);
		}
	}
}));
vi.mock('#lib/me.svelte.ts', () => ({
	session: {
		get config() {
			return state.config;
		}
	}
}));

let app: ReturnType<typeof mount> | null = null;
afterEach(() => {
	if (app) unmount(app);
	app = null;
	state.config = null;
	state.url = 'https://reeve.example.com/install';
	document.body.innerHTML = '';
});

function open(c: InstanceConfig | null) {
	state.config = c;
	app = mount(Page, { target: document.body });
	flushSync();
}
const text = () => document.body.textContent ?? '';
const code = () => [...document.body.querySelectorAll('pre code')].map((c) => c.textContent);

describe('install page', () => {
	it('shows the install and sign-in lines for this instance while it serves the CLI', () => {
		open(config({ cli_offered: true }));
		expect(code()).toEqual([
			"curl -q --proto '=https' --tlsv1.2 -fsS https://reeve.example.com/cli/install.sh | sh",
			'[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12; irm https://reeve.example.com/cli/install.ps1 | iex',
			'reeve auth login --url https://reeve.example.com'
		]);
		expect(text()).toContain('REEVE_URL=https://reeve.example.com');
		// The guide is the server's, not a page of this client: a full navigation.
		const guide = document.body.querySelector('a[href="/cli/README.md"]');
		expect(guide?.getAttribute('rel')).toBe('external');
	});

	it('asks for an admin when the instance does not serve the CLI', () => {
		open(config({ cli_offered: false }));
		expect(code()).toEqual([]);
		expect(text()).toContain('This instance does not serve the CLI. Ask your admin how to install it.');
		expect(document.body.querySelector('a[href="/cli/README.md"]')).toBeNull();
	});

	it('waits for the instance config before saying anything about the CLI', () => {
		open(null);
		expect(text()).toContain('Loading…');
		expect(code()).toEqual([]);
		expect(text()).not.toContain('does not serve the CLI');
	});

	it('installs over plain http, without a proxy, on a loopback instance', () => {
		state.url = 'http://127.0.0.1:7474/install';
		open(config({ cli_offered: true }));
		expect(code()[0]).toBe("curl -q --noproxy '*' -fsS http://127.0.0.1:7474/cli/install.sh | sh");
	});

	it('shows no line to paste for a host the shell could misread', () => {
		state.url = "https://a$(id).example.com/install";
		open(config({ cli_offered: true }));
		expect(code()).toEqual([]);
	});

	it('says that agents on your computer use the CLI, not MCP, whether or not it is served', () => {
		for (const offered of [true, false]) {
			open(config({ cli_offered: offered }));
			expect(text()).toContain('Do not add https://reeve.example.com/mcp as an MCP server');
			unmount(app!);
			app = null;
		}
	});
});
