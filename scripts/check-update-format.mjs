import { execFileSync } from 'node:child_process'
import { mkdtemp, readFile, readdir, rm } from 'node:fs/promises'
import { dirname, join, resolve } from 'node:path'
import { tmpdir } from 'node:os'
import { selectReleaseFile } from './select-release-file.mjs'
const target = process.argv[2]
const { version } = JSON.parse(await readFile(new URL('../package.json', import.meta.url), 'utf8'))
const { productName } = JSON.parse(await readFile(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'))
const release = join('src-tauri', 'target', target, 'release')
function check(file, expected) {
  const value = execFileSync(resolve(file), ['--print-update-format'], {
    encoding: 'utf8',
    env: { ...process.env, APPIMAGE_EXTRACT_AND_RUN: '1' },
    timeout: 60000
  }).trim()
  if (value !== expected) throw new Error(`Wrong update format: expected ${expected}, got ${value}`)
  const mode = execFileSync(resolve(file), ['--print-update-install-mode'], {
    encoding: 'utf8', env: { ...process.env, APPIMAGE_EXTRACT_AND_RUN: '1' }, timeout: 60000
  }).trim()
  if (mode !== 'automatic')
    throw new Error(`Wrong update install mode for ${expected}: ${mode}`)
  if (expected === 'nsis' || expected === 'app') {
    const launcher = resolve(dirname(file), expected === 'nsis' ? 'codex-launcher.exe' : 'codex-launcher')
    const report = execFileSync(launcher, ['--launch', join(dirname(launcher), 'missing.app')], {
      encoding: 'utf8', timeout: 10000
    })
    if (JSON.parse(report).status !== 'invalid') throw new Error('Invalid packaged Codex launcher response')
  }
  console.log(`Native update format verified: ${expected}`)
}
if (target.includes('windows')) {
  // Tauri restores the raw executable after bundling. Inspect the actual installer payload.
  const folder = join(release, 'bundle', 'nsis')
  const installer = selectReleaseFile(await readdir(folder), version, '.exe')
  const directory = await mkdtemp(join(tmpdir(), 'aihubmix-nsis-check-'))
  try {
    execFileSync('7z', ['x', resolve(folder, installer), `-o${directory}`, '-y'], { stdio: 'pipe' })
    const binary = (await readdir(directory, { recursive: true })).find((name) =>
      name.endsWith('cc-switch.exe')
    )
    if (!binary) throw new Error('NSIS app payload is missing')
    check(join(directory, binary), 'nsis')
  } finally {
    await rm(directory, { recursive: true, force: true })
  }
} else if (target.includes('apple')) {
  check(
    join(release, 'bundle', 'macos', `${productName}.app`, 'Contents', 'MacOS', 'cc-switch'),
    'app'
  )
} else if (target.includes('linux')) {
  const image = selectReleaseFile(await readdir(join(release, 'bundle', 'appimage')), version, '.AppImage')
  check(join(release, 'bundle', 'appimage', image), 'appimage')
  const deb = selectReleaseFile(await readdir(join(release, 'bundle', 'deb')), version, '.deb')
  const directory = await mkdtemp(join(tmpdir(), 'aihubmix-deb-check-'))
  try {
    execFileSync('dpkg-deb', ['--extract', join(release, 'bundle', 'deb', deb), directory])
    check(join(directory, 'usr', 'bin', 'cc-switch'), 'deb')
  } finally {
    await rm(directory, { recursive: true, force: true })
  }
} else throw new Error('Unknown target')
