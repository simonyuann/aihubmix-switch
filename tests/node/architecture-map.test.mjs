import assert from 'node:assert/strict'
import test from 'node:test'
import { buildMap } from '../../scripts/architecture-map.mjs'

test('native paths resolve to the deepest declared module, once per pair', () => {
  const { native } = buildMap({
    launch: ['start.rs', ['tools::cli::run', 'tools::cli::Options', 'tauri::State', 'launch::self_ref']],
    tools: ['tools/mod.rs', []],
    'tools::cli': ['tools/cli.rs', ['launch::start']],
    unused: ['unused.rs', []]
  }, { modules: [], edges: [] })
  assert.equal(native.paths.launch, 'src-tauri/src/start.rs')
  assert.deepEqual(native.modules, ['launch', 'tools', 'tools::cli', 'unused'])
  assert.deepEqual(native.edges, [['launch', 'tools::cli', 'native'], ['tools::cli', 'launch', 'native']])
  assert.deepEqual(native.cycles, [['launch', 'tools::cli']])
})

test('renderer cycles use only eager imports and preserve all labels', () => {
  const edges = [
    ['a', 'b', 'eager'], ['b', 'a', 'lazy'], ['b', 'a', 'type'],
    ['b', 'c', 'eager'], ['c', 'b', 'eager'], ['d', 'd', 'eager']
  ]
  const { renderer } = buildMap({}, { modules: ['a', 'b', 'c', 'd'], edges })
  assert.deepEqual(renderer.cycles, [['b', 'c'], ['d']])
  assert.deepEqual(renderer.edges, edges)
  assert.throws(() => buildMap({}, { modules: ['a'], edges }), /Unknown module/)
})
