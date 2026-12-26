// Print the public API breakages between two builds of a TypeScript package, as JSON.
//
// Usage: node ts_api_diff.mjs BASE_PACKAGE_DIR HEAD_PACKAGE_DIR
//
// Every `exports` entry's declarations are loaded from both builds into one program, with the head
// package's own `typescript`. A removed entry or export breaks. A value export breaks when its head
// type isn't assignable to its base type (a caller of the base can't use the head). A class breaks
// when its head instance type isn't assignable to the base's. An interface, type alias or enum breaks
// unless the two are mutually assignable; a generic one whose declaration text changed is reported as
// changed, since its compatibility can't be checked without instantiating it.
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { createRequire } from 'node:module'

const [baseDir, headDir] = process.argv.slice(2).map((d) => path.resolve(d))
const ts = createRequire(path.join(headDir, 'package.json'))('typescript')

function typesOf(target) {
  if (typeof target === 'string') return target.endsWith('.d.ts') ? target : undefined
  if (!target || typeof target !== 'object') return undefined
  if (typeof target.types === 'string') return target.types
  for (const value of Object.values(target)) {
    const found = typesOf(value)
    if (found) return found
  }
  return undefined
}

function entries(dir) {
  const pkg = JSON.parse(fs.readFileSync(path.join(dir, 'package.json'), 'utf8'))
  const out = new Map()
  const exp = pkg.exports
  if (exp && typeof exp === 'object' && Object.keys(exp).some((k) => k.startsWith('.'))) {
    for (const [subpath, target] of Object.entries(exp)) {
      if (subpath.includes('*')) continue
      const types = typesOf(target)
      if (types) out.set(subpath, path.resolve(dir, types))
    }
  } else {
    const types = typesOf(exp) ?? pkg.types ?? pkg.typings
    if (types) out.set('.', path.resolve(dir, types))
  }
  return { name: pkg.name, entries: out }
}

const base = entries(baseDir)
const head = entries(headDir)
const breakages = []
const pairs = []
for (const [subpath, file] of base.entries) {
  const spec = `${base.name}${subpath.slice(1)}`
  if (!head.entries.has(subpath)) breakages.push({ symbol: spec, kind: 'removed', detail: `entry point ${spec} removed` })
  else pairs.push({ spec, base: file, head: head.entries.get(subpath) })
}

const strip = (f) => f.replace(/\.d\.[cm]?ts$/, '')
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'ts-api-'))
const check = path.join(tmp, 'check.ts')
fs.writeFileSync(
  check,
  pairs.map((p, i) => `import * as B${i} from ${JSON.stringify(strip(p.base))}\nimport * as H${i} from ${JSON.stringify(strip(p.head))}\n`).join(''),
)
const program = ts.createProgram([check], {
  noEmit: true,
  strict: true,
  skipLibCheck: true,
  target: ts.ScriptTarget.ES2022,
  module: ts.ModuleKind.ESNext,
  moduleResolution: ts.ModuleResolutionKind.Bundler,
  types: [],
})
const checker = program.getTypeChecker()
const source = program.getSourceFile(check)
const unresolved = ts.getPreEmitDiagnostics(program, source).filter((d) => d.code === 2307)
if (unresolved.length) {
  console.error(unresolved.map((d) => ts.flattenDiagnosticMessageText(d.messageText, '\n')).join('\n'))
  process.exit(2)
}
const modules = source.statements.filter(ts.isImportDeclaration).map((d) => checker.getSymbolAtLocation(d.moduleSpecifier))

const resolve = (s) => (s.flags & ts.SymbolFlags.Alias ? checker.getAliasedSymbol(s) : s)
const generic = (s) => (s.declarations ?? []).some((d) => d.typeParameters && d.typeParameters.length)
const declText = (s) =>
  (s.declarations ?? [])
    .map((d) => d.getText().replace(/\/\*[\s\S]*?\*\/|\/\/.*$/gm, '').replace(/\s+/g, ' ').trim())
    .join('\n')
const assignable = (from, to) => checker.isTypeAssignableTo(from, to)

pairs.forEach((pair, i) => {
  const exportsOf = (m) => new Map(checker.getExportsOfModule(m).map((s) => [s.escapedName, s]))
  const before = exportsOf(modules[2 * i])
  const after = exportsOf(modules[2 * i + 1])
  for (const [name, b0] of before) {
    const symbol = `${pair.spec}:${name}`
    const h0 = after.get(name)
    if (!h0) {
      breakages.push({ symbol, kind: 'removed', detail: `${name} is no longer exported from ${pair.spec}` })
      continue
    }
    const b = resolve(b0)
    const h = resolve(h0)
    if (b.flags & ts.SymbolFlags.Value) {
      if (!(h.flags & ts.SymbolFlags.Value)) {
        breakages.push({ symbol, kind: 'incompatible', detail: `${name} is no longer a value` })
        continue
      }
      const tb = checker.getTypeOfSymbol(b)
      const th = checker.getTypeOfSymbol(h)
      if (!assignable(th, tb)) {
        breakages.push({ symbol, kind: 'incompatible', detail: `${name}: ${checker.typeToString(th)} is not assignable to ${checker.typeToString(tb)}` })
        continue
      }
    }
    const typeFlags = ts.SymbolFlags.Interface | ts.SymbolFlags.TypeAlias | ts.SymbolFlags.Class | ts.SymbolFlags.Enum
    if (!(b.flags & typeFlags)) continue
    if (!(h.flags & typeFlags)) {
      breakages.push({ symbol, kind: 'incompatible', detail: `${name} is no longer a type` })
      continue
    }
    if (generic(b) || generic(h)) {
      if (declText(b) !== declText(h)) breakages.push({ symbol, kind: 'changed', detail: `generic ${name} changed; its compatibility isn't checked` })
      continue
    }
    const db = checker.getDeclaredTypeOfSymbol(b)
    const dh = checker.getDeclaredTypeOfSymbol(h)
    const ok = b.flags & ts.SymbolFlags.Class ? assignable(dh, db) : assignable(dh, db) && assignable(db, dh)
    if (!ok) breakages.push({ symbol, kind: 'incompatible', detail: `type ${name} changed incompatibly` })
  }
})
fs.rmSync(tmp, { recursive: true, force: true })
console.log(JSON.stringify(breakages))
