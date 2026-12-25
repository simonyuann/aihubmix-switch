// Convert the exact inventories used by the ownership tests into a queryable map.
// The native pass follows explicit module paths, without resolving reexports.
import { readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { pathToFileURL } from 'node:url'

function nativeGraph(inventory) {
  const modules = Object.keys(inventory).sort()
  const edges = []
  for (const id of modules) {
    const dependencies = new Set()
    for (const reference of inventory[id][1]) {
      let target = reference
      // Strip function, type and enum names until we find the declaring file.
      while (target && !Object.hasOwn(inventory, target)) {
        const end = target.lastIndexOf('::')
        if (end === -1) break
        target = target.slice(0, end)
      }
      if (target !== id && Object.hasOwn(inventory, target)) dependencies.add(target)
    }
    for (const target of [...dependencies].sort()) edges.push([id, target, 'native'])
  }
  return { modules, edges }
}

// Partition by mutual reachability. Type references and lazy imports are
// visible in the index but do not take part in renderer initialization.
function components(modules, edges) {
  const outgoing = new Map(modules.map(id => [id, []]))
  const incoming = new Map(modules.map(id => [id, []]))
  for (const [from, to, kind] of edges) {
    if (!outgoing.has(from) || !incoming.has(to)) throw new Error(`Unknown module in ${from} to ${to}`)
    if (kind === 'type' || kind === 'lazy') continue
    outgoing.get(from).push(to)
    incoming.get(to).push(from)
  }
  const visited = new Set()
  const order = []
  function visit(id, graph, result) {
    if (visited.has(id)) return
    visited.add(id)
    for (const other of graph.get(id)) visit(other, graph, result)
    result.push(id)
  }
  for (const id of modules) visit(id, outgoing, order)
  visited.clear()
  const cycles = []
  for (const id of order.reverse()) {
    if (visited.has(id)) continue
    const group = []
    visit(id, incoming, group)
    if (group.length > 1 || outgoing.get(id).includes(id)) cycles.push(group.sort())
  }
  return cycles.sort((a, b) => b.length - a.length || (a[0] < b[0] ? -1 : 1))
}

export function buildMap(inventory, renderer) {
  const native = nativeGraph(inventory)
  return {
    native: {
      ...native,
      paths: Object.fromEntries(native.modules.map(id => [id, 'src-tauri/src/' + inventory[id][0]])),
      cycles: components(native.modules, native.edges)
    },
    renderer: { ...renderer, cycles: components(renderer.modules, renderer.edges) }
  }
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  const [, , dir, id] = process.argv
  if (!dir) throw new Error('Use node scripts/architecture-map.mjs REPORT_DIR [MODULE]')
  const read = name => JSON.parse(readFileSync(join(dir, name + '.json'), 'utf8'))
  const map = buildMap(read('native'), read('renderer'))
  if (id) {
    const graph = Object.values(map).find(g => g.modules.includes(id))
    if (!graph) throw new Error(`No module named ${id}`)
    console.log(JSON.stringify({
      path: graph.paths?.[id] ?? id,
      dependencies: graph.edges.filter(([from]) => from === id),
      dependants: graph.edges.filter(([, to]) => to === id),
      cycle: graph.cycles.find(group => group.includes(id)) ?? []
    }, null, 2))
  } else {
    writeFileSync(join(dir, 'architecture.json'), JSON.stringify(map) + '\n')
    for (const [side, graph] of Object.entries(map)) {
      const counts = {}
      for (const [, , kind] of graph.edges) counts[kind] = (counts[kind] ?? 0) + 1
      console.log(side, graph.modules.length, 'modules', counts, 'cyclic group sizes', graph.cycles.map(g => g.length))
    }
  }
}
