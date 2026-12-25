"""Offline source contract; no GUI, helper, updater, project or network execution."""
import hashlib
import json
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
IDS = json.loads((ROOT / 'packaging/aha/identities.json').read_text(encoding='utf-8'))
STABLE, NIGHTLY = IDS
NAME = STABLE['upstream'].lower()


def text(rel):
    return (ROOT / rel).read_text(encoding='utf-8')


def live_update(source):
    return re.search(r'(?:craft_update|craft::update|self_update)::|\b(?:updates_rt|UPDATE_APP)\b|\b(?:start_pending_update|enable_update_checks?|set_startup_update_check)\s*\(', source)


class Edition(unittest.TestCase):
    def test_exact_channel_identities(self):
        self.assertEqual(hashlib.sha256((ROOT / 'packaging/aha/identities.json').read_bytes()).hexdigest(), '0549c725e15b506bbc18f460662f313aef17516def927b065bd418c38674b4ad')
        self.assertEqual(NIGHTLY['app_id'], STABLE['app_id'] + '.nightly')
        self.assertEqual(NIGHTLY['package'], STABLE['package'] + '-nightly')
        windows = text('crates/ui-egui/src/os_window.rs')
        metadata = text(f'apps/{NAME}/build.rs')
        for key in ('app_id', 'cli', 'package', 'control_env', 'profile', 'upgrade_code'):
            self.assertNotEqual(STABLE[key].casefold(), NIGHTLY[key].casefold())
        for item in IDS:
            self.assertEqual(item['profile'], item['app_id'])
            self.assertIn('"' + item['app_id'] + '"', windows)
            for token in (item['display'], item['package'], item['package'] + '.exe'):
                self.assertIn('"' + token + '"', metadata)
            prefix = ROOT / 'packaging/aha' / item['channel']
            desktop = (prefix / 'linux' / (item['app_id'] + '.desktop')).read_text(encoding='utf-8').splitlines()
            for line in ('Name=' + item['display'], 'Exec=' + item['package'] + ' %F', 'TryExec=' + item['package'],
                         'Icon=' + item['app_id'], 'StartupWMClass=' + item['app_id']):
                self.assertEqual(desktop.count(line), 1)
            # Fail closed until both installer families have their dedicated reviewed sources.
            policy = json.loads((prefix / 'windows/install-policy.json').read_bytes())
            self.assertEqual(policy['upgradeCode'], item['upgrade_code'])
            self.assertEqual(policy['id'], item['package'])
            self.assertIn(item['package'] + '.exe', policy['payloads'])
            self.assertIn(item['cli'] + '.exe', policy['payloads'])
            self.assertIn('<string>' + item['app_id'] + '</string>', (prefix / 'macos/Info.plist.in').read_text(encoding='utf-8'))

    def test_commands_follow_the_identity_ledger(self):
        # Compare the complete map: do not allow aliases, launcher arguments, profile
        # environment, missing roles or a switch to qualified during an upstream sync.
        rows = []
        for item in IDS:
            gui, cli = item['package'], item['cli']
            self.assertEqual(cli, gui + '-cli')
            rows.append(dict(channel=item['channel'], display=item['display'], app_id=item['app_id'],
                             upgrade_code=item['upgrade_code'], gui=gui, cli=cli, aliases=[],
                             windows_executables=[gui + '.exe', cli + '.exe'],
                             linux_commands=['bin/' + gui, 'bin/' + cli],
                             macos_bundle=item['display'] + '.app', macos_main='Contents/MacOS/' + gui,
                             injected_arguments=[], profile_environment=[], qualified=False))
        expected = dict(schema=1, source_targets={'gui': NAME, 'cli': NAME + '-cli'}, editions=rows)
        self.assertEqual((ROOT / 'packaging/aha/commands.json').read_bytes(),
                         (json.dumps(expected, sort_keys=True, indent=2, ensure_ascii=False) + '\n').encode())

    def test_cli_build_names_by_channel(self):
        mapping = json.loads(text('packaging/aha/commands.json'))
        editions = {row['channel']: row for row in mapping['editions']}
        env = NAME.upper()
        app, build = text(f'apps/{NAME}/build.rs'), text(f'apps/{NAME}-cli/build.rs')
        # Both scripts select the channel from the same variable, and rebuild when it changes.
        for source in (app, build):
            self.assertEqual(re.findall(r'match (?:std::)?env::var\("(\w+)"\)\.as_deref\(\)', source), [f'{env}_BUILD_CHANNEL'])
        compact = re.sub(r'\s+', '', build)
        self.assertIn('Ok("nightly-v1")=>true,', compact)
        self.assertIn('Ok("stable"|"")|Err(VarError::NotPresent)=>false,', compact)
        # Both read the same version variables, and cargo watches every one of them.
        def inputs(source, pattern):
            return set(re.findall(pattern % f'({env}_(?:VERSION|OVERRIDE_VERSION|BUILD_LABEL))', source))
        read = inputs(app, r'env::var\("%s"\)')
        self.assertIn(f'{env}_VERSION', read)
        self.assertEqual(inputs(build, r'env::var\("%s"\)'), read)
        for source in (app, build):
            self.assertEqual(inputs(source, r'cargo:rerun-if-env-changed=%s"'), read)
        self.assertIn(f'#[path = "../{NAME}/src/build_channel.rs"]', build)
        for name, value in (('COMMAND', 'command'), ('DISPLAY', 'display'), ('VERSION', 'version')):
            self.assertEqual(re.findall(r'cargo:rustc-env=AHA_CLI_%s=([^"]*)"' % name, build), ['{' + value + '}'])
        branches = re.findall(
            r'let\s+\(command,\s*display,\s*version\)\s*=\s*if\s+nightly\s*\{\s*'
            r'\(\s*"([^"]+)",\s*"([^"]+)",\s*(feed\(\)\?|built)\)\s*\}\s*else\s*\{\s*\(\s*"([^"]+)",\s*"([^"]+)",', build)
        self.assertEqual([(a, b, d, e) for a, b, _, d, e in branches],
                         [(editions['nightly']['cli'], editions['nightly']['display'],
                           editions['stable']['cli'], editions['stable']['display'])])
        # The tool prints what the build script set, not a name or version of its own.
        sources = [text(str(p.relative_to(ROOT))) for p in sorted((ROOT / f'apps/{NAME}-cli/src').rglob('*.rs'))]
        for key in ('COMMAND', 'DISPLAY', 'VERSION'):
            self.assertTrue(any(f'env!("AHA_CLI_{key}")' in s for s in sources), key)
        for source in sources:
            self.assertNotRegex(source, r'(?:name = |OsString::from\()"%s-cli"' % NAME)

    def test_no_runtime_updater_or_inherited_consent(self):
        for sample in ('self_update::finish(', 'set_startup_update_check(true)', 'craft::update::suite::ANY',
                       'craft_update::client', 'ui.updates_rt', 'const UPDATE_APP:', 'x.start_pending_update()'):
            self.assertTrue(live_update(sample), sample)
        for folder in (f'apps/{NAME}/src', f'apps/{NAME}-web/src', 'crates/ui-egui/src'):
            sources = sorted((ROOT / folder).rglob('*.rs'))
            self.assertTrue(sources, folder)
            for source in sources:
                body = source.read_text(encoding='utf-8')
                with self.subTest(path=str(source.relative_to(ROOT))):
                    self.assertFalse(live_update(body))
                    self.assertNotIn('AgentSwitch::watch(', body)
                    self.assertNotIn('launcher_allows(', body)
        main = text(f'apps/{NAME}/src/main.rs')
        policy = text(f'apps/{NAME}/src/studio_profile.rs')
        for needle in ('AgentSwitch::', 'AgentLink::', 'control_server::', 'with_agents(', '.with_control(', 'server_token(', 'listen_with(', 'server::listen('):
            self.assertNotIn(needle, main)
        self.assertIn('studio_profile::guard();', main)
        self.assertIn('studio_profile::confirm(&', main)
        self.assertIn('studio_profile::arguments(argv)', main)
        self.assertIn('process_identity::initialize(studio_profile::id())', main)
        for item in IDS:
            self.assertIn('"' + item['profile'] + '"', policy)
        self.assertIn('arg == "--finish-update"', main)
        self.assertNotIn('remove_stale_connection(', main)
        for item in IDS:
            self.assertIn('"' + item['control_env'] + '"', policy)

    def test_channel_artwork(self):
        proof = json.loads(text('assets/app-icon/nightly-provenance.json'))
        self.assertEqual(proof['channels'], IDS)
        for path, row in proof['assets'].items():
            self.assertEqual(hashlib.sha256((ROOT / 'assets/app-icon' / path).read_bytes()).hexdigest(), row['sha256'])
        for suffix, sizes in [('.ico', [16, 20, 24, 32, 40, 48, 64, 128, 256]),
                              ('.icns', [16, 32, 64, 128, 256, 512, 1024, 32, 64, 256, 512])]:
            a, b = [proof['assets'][NAME + infix + suffix]['frames'] for infix in ('', '-nightly')]
            self.assertEqual([frame['dimensions'] for frame in a], [[n, n] for n in sizes])
            for x, y in zip(a, b, strict=True):
                self.assertEqual(x['dimensions'], y['dimensions'])
                self.assertEqual(x['alpha_sha256'], y['alpha_sha256'])
                self.assertNotEqual(x['rgba_sha256'], y['rgba_sha256'])


if __name__ == '__main__':
    unittest.main()
