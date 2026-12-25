import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import ts from "typescript";
import { beforeAll, describe, expect, it } from "vitest";

const ROOT = path.resolve(__dirname, "../..");

function registeredCommands(): string[] {
  const lib = readFileSync(path.join(ROOT, "src-tauri/src/lib.rs"), "utf8");
  const handler = lib.match(/generate_handler!\[([\s\S]*?)\][);]/);
  if (!handler) throw new Error("generate_handler! not found in lib.rs");
  return [...handler[1].matchAll(/^\s*([\w:]+),?\s*$/gm)].map(
    (m) => m[1].split("::").pop()!,
  );
}

// Reuse the application's include list and path aliases for every boundary check.
const relative = (file: string) =>
  path.relative(ROOT, file).split(path.sep).join("/");
const project = ts.readConfigFile(
  path.join(ROOT, "tsconfig.json"),
  ts.sys.readFile,
);
if (project.error) throw new Error(String(project.error.messageText));
const { options, fileNames } = ts.parseJsonConfigFileContent(
  project.config,
  ts.sys,
  ROOT,
);
const files = fileNames
  .filter((file) => relative(file).startsWith("src/"))
  .filter((file) => !/\.(?:d|spec|test)\.[jt]sx?$/.test(file))
  .map((file) =>
    ts.createSourceFile(
      file,
      readFileSync(file, "utf8"),
      ts.ScriptTarget.Latest,
      true,
    ),
  );

type ImportKind = "eager" | "type" | "lazy";
type ImportEdge = [from: string, to: string, kind: ImportKind];

// With verbatimModuleSyntax only a whole-clause 'import type' or
// 'export type' is erased. Inline type names may leave a side-effect import.
function importGraph(sources = files, host: ts.ModuleResolutionHost = ts.sys) {
  const graph = new Map(
    sources.map((file) => [relative(file.fileName), new Set<string>()]),
  );
  const edges = new Map<string, ImportEdge>();
  const cache = ts.createModuleResolutionCache(ROOT, (name) => name, options);
  for (const file of sources) {
    const source = relative(file.fileName);
    walk(file, (node) => {
      let spec: ts.Node | undefined;
      let kind: ImportKind;
      if (ts.isImportDeclaration(node)) {
        spec = node.moduleSpecifier;
        kind = node.importClause?.isTypeOnly ? "type" : "eager";
      } else if (ts.isExportDeclaration(node)) {
        spec = node.moduleSpecifier;
        kind = node.isTypeOnly ? "type" : "eager";
      } else if (
        ts.isCallExpression(node) &&
        node.expression.kind === ts.SyntaxKind.ImportKeyword
      ) {
        spec = node.arguments[0];
        kind = "lazy";
      } else if (
        ts.isImportTypeNode(node) &&
        ts.isLiteralTypeNode(node.argument)
      ) {
        spec = node.argument.literal;
        kind = "type";
      } else return;
      if (!spec || !ts.isStringLiteralLike(spec)) return;
      const found = ts.resolveModuleName(
        spec.text,
        file.fileName,
        options,
        host,
        cache,
      ).resolvedModule;
      if (!found || found.isExternalLibraryImport) return;
      const target = relative(found.resolvedFileName);
      if (!graph.has(target)) return;
      const edge: ImportEdge = [source, target, kind];
      // NUL cannot occur in a path, so sorting keys orders each field in turn.
      edges.set(edge.join("\0"), edge);
      if (kind === "eager") graph.get(source)!.add(target);
    });
  }
  return {
    graph,
    modules: [...graph.keys()].sort(),
    edges: [...edges.keys()].sort().map((key) => edges.get(key)!),
  };
}

describe("Renderer dependency direction", () => {
  const { graph, modules, edges } = importGraph();

  beforeAll(() => {
    const dir = process.env.AIHUB_ARCH_REPORT_DIR;
    if (!dir) return;
    mkdirSync(dir, { recursive: true });
    writeFileSync(
      path.join(dir, "renderer.json"),
      JSON.stringify({ modules, edges }),
    );
  });

  it("keeps isolated modules and distinct labels for each local dependency", () => {
    const fixture = new Map([
      ["src/isolated.ts", ""],
      ["src/c.ts", 'import { type T } from "./b"; import(`./a`);'],
      ["src/b.ts", 'export type { T } from "./a"; type U = import("./c").U;'],
      [
        "src/a.ts",
        [
          'import "./b";',
          'import "@/b";',
          'import type { T } from "@/b";',
          'import("./b");',
          'export * from "./c";',
          'import "react";',
          "import(variable);",
        ].join("\n"),
      ],
    ]);
    const sources = [...fixture].map(([name, text]) =>
      ts.createSourceFile(path.join(ROOT, name), text, ts.ScriptTarget.Latest),
    );
    const result = importGraph(sources, {
      fileExists: (file) => fixture.has(relative(file)),
      readFile: (file) => fixture.get(relative(file)),
    });
    expect(result.modules).toEqual([
      "src/a.ts",
      "src/b.ts",
      "src/c.ts",
      "src/isolated.ts",
    ]);
    expect(result.edges).toEqual([
      ["src/a.ts", "src/b.ts", "eager"],
      ["src/a.ts", "src/b.ts", "lazy"],
      ["src/a.ts", "src/b.ts", "type"],
      ["src/a.ts", "src/c.ts", "eager"],
      ["src/b.ts", "src/a.ts", "type"],
      ["src/b.ts", "src/c.ts", "type"],
      ["src/c.ts", "src/a.ts", "lazy"],
      ["src/c.ts", "src/b.ts", "eager"],
    ]);
    expect(result.graph.get("src/a.ts")).toEqual(
      new Set(["src/b.ts", "src/c.ts"]),
    );
    expect(result.graph.get("src/b.ts")).toEqual(new Set());
    expect(result.graph.get("src/c.ts")).toEqual(new Set(["src/b.ts"]));
  });

  it("keeps libraries, configuration and utilities independent of views, contexts and hooks", () => {
    const violations = edges.filter(
      ([from, to]) =>
        /^src\/(?:(lib|config|utils|types)\/|types\.ts$)/.test(from) &&
        /^src\/(?:(components|contexts|hooks|tray-panel)\/|(main|App|CcWorkspace)\.tsx$)/.test(
          to,
        ),
    );
    expect(violations).toEqual([]);
  });

  it("keeps shared UI independent of feature screens and domain APIs", () => {
    const violations = edges.filter(
      ([from, to]) =>
        from.startsWith("src/components/ui/") &&
        ((to.startsWith("src/components/") &&
          !to.startsWith("src/components/ui/")) ||
          /^src\/(hooks|contexts|lib\/(api|query))\//.test(to)),
    );
    expect(violations).toEqual([]);
  });

  it("keeps eager imports and re-exports acyclic", () => {
    expect(options.verbatimModuleSyntax).toBe(true);
    expect(graph.get("src/main.tsx")?.size).toBeGreaterThan(0);
    const visited = new Set<string>();
    const stack: string[] = [];
    const visit = (file: string) => {
      const loop = stack.indexOf(file);
      if (loop >= 0) throw new Error([...stack.slice(loop), file].join(" -> "));
      if (visited.has(file)) return;
      visited.add(file);
      stack.push(file);
      graph.get(file)!.forEach(visit);
      stack.pop();
    };
    graph.forEach((_, file) => visit(file));
  });
});

function walk(node: ts.Node, visit: (node: ts.Node) => void) {
  visit(node);
  node.forEachChild((child) => walk(child, visit));
}

/** The named function a string sits in: `api.method`, `function name`, `const name = () =>`. */
interface Wrapper {
  object?: string;
  name: ts.Identifier;
}

function enclosingWrapper(node: ts.Node): Wrapper | undefined {
  for (let n = node.parent; n; n = n.parent) {
    let name: ts.Node | undefined;
    let member: ts.Node | undefined;
    if (ts.isFunctionDeclaration(n)) name = n.name;
    else if (ts.isMethodDeclaration(n)) [name, member] = [n.name, n];
    else if (ts.isArrowFunction(n) || ts.isFunctionExpression(n)) {
      if (ts.isPropertyAssignment(n.parent))
        [name, member] = [n.parent.name, n.parent];
      else if (ts.isVariableDeclaration(n.parent)) name = n.parent.name;
    }
    if (!name || !ts.isIdentifier(name)) continue;
    const literal = member?.parent;
    const holder = literal?.parent;
    return holder &&
      ts.isVariableDeclaration(holder) &&
      ts.isIdentifier(holder.name)
      ? { object: holder.name.text, name }
      : { name };
  }
  return undefined;
}

function identifiersByName(files: ts.SourceFile[]) {
  const index = new Map<string, ts.Identifier[]>();
  for (const file of files)
    walk(file, (node) => {
      if (!ts.isIdentifier(node)) return;
      const named = index.get(node.text) ?? [];
      named.push(node);
      index.set(node.text, named);
    });
  return index;
}

/** `mcpApi` used as a value (passed around), so its members may be called as `api.x`. */
function escapes(object: string, index: Map<string, ts.Identifier[]>) {
  return (index.get(object) ?? []).some((node) => {
    const parent = node.parent;
    return !(
      (ts.isPropertyAccessExpression(parent) && parent.expression === node) ||
      (ts.isVariableDeclaration(parent) && parent.name === node) ||
      ts.isImportSpecifier(parent) ||
      ts.isExportSpecifier(parent) ||
      ts.isTypeQueryNode(parent)
    );
  });
}

/** Whether anything in src/ (outside tests) uses the wrapper. */
function isReferenced(
  wrapper: Wrapper,
  index: Map<string, ts.Identifier[]>,
): boolean {
  const { object, name } = wrapper;
  const anyAccess = object === undefined || escapes(object, index);
  return (index.get(name.text) ?? []).some((node) => {
    if (node === name) return false;
    if (object === undefined) return true;
    const parent = node.parent;
    if (ts.isPropertyAccessExpression(parent) && parent.name === node) {
      const owner = parent.expression;
      return (
        anyAccess ||
        owner.kind === ts.SyntaxKind.ThisKeyword ||
        (ts.isIdentifier(owner) && owner.text === object)
      );
    }
    if (ts.isBindingElement(parent)) {
      const holder = parent.parent.parent;
      return (
        ts.isVariableDeclaration(holder) &&
        !!holder.initializer &&
        ts.isIdentifier(holder.initializer) &&
        holder.initializer.text === object
      );
    }
    return false;
  });
}

// Index actual IPC calls. Translations, error codes and dead constants that
// happen to spell a command do not prove the renderer calls it.
function commandSites(sources = files) {
  const sites = new Map<string, ts.CallExpression[]>();
  const violations: string[] = [];
  const core = "@tauri-apps/api/core";
  // Bind just the adapters. A parameter or object method with the same name
  // as an imported alias must not be counted as an IPC call.
  const adapters = new Map(
    sources
      .filter((file) => file.text.includes(core))
      .map((file) => [file.fileName, file]),
  );
  const settings = { noResolve: true, noLib: true, types: [] };
  const checker = ts
    .createProgram([...adapters.keys()], settings, {
      ...ts.createCompilerHost(settings),
      getSourceFile: (name) => adapters.get(name),
    })
    .getTypeChecker();
  for (const file of adapters.values()) {
    const source = relative(file.fileName);
    const invokeNames = new Map<string, ts.Symbol>();
    for (const node of file.statements) {
      if (
        !ts.isImportDeclaration(node) ||
        !ts.isStringLiteral(node.moduleSpecifier) ||
        node.moduleSpecifier.text !== core
      )
        continue;
      const bindings = node.importClause?.namedBindings;
      if (!bindings) continue;
      if (ts.isNamespaceImport(bindings)) {
        violations.push(source + " must use named Tauri imports");
        continue;
      }
      for (const { name, propertyName } of bindings.elements) {
        if ((propertyName ?? name).text === "invoke") {
          const symbol = checker.getSymbolAtLocation(name);
          if (!symbol) throw new Error("Cannot bind invoke in " + source);
          invokeNames.set(name.text, symbol);
        }
      }
    }
    if (
      invokeNames.size &&
      !(
        source.startsWith("src/lib/") && !source.startsWith("src/lib/query/")
      ) &&
      source !== "src/tray-panel/api.ts"
    ) {
      violations.push(source + " must call a domain API");
    }
    walk(file, (node) => {
      if (
        ts.isStringLiteralLike(node) &&
        node.text === core &&
        (ts.isCallExpression(node.parent) ||
          ts.isExportDeclaration(node.parent))
      ) {
        violations.push(source + " must import Tauri directly");
        return;
      }
      if (
        !ts.isIdentifier(node) ||
        !invokeNames.has(node.text) ||
        ts.isImportSpecifier(node.parent)
      )
        return;
      const call = node.parent;
      const symbol = ts.isShorthandPropertyAssignment(call)
        ? checker.getShorthandAssignmentValueSymbol(call)
        : checker.getSymbolAtLocation(node);
      if (symbol !== invokeNames.get(node.text)) return;
      if (!ts.isCallExpression(call) || call.expression !== node) {
        violations.push(source + " must call invoke directly");
        return;
      }
      const command = call.arguments[0];
      if (!command || !ts.isStringLiteralLike(command)) {
        violations.push(source + " must use an explicit command name");
        return;
      }
      const calls = sites.get(command.text) ?? [];
      calls.push(call);
      sites.set(command.text, calls);
    });
  }
  return { sites, violations };
}

describe("Tauri command registry", () => {
  const registered = new Set(registeredCommands());
  const { sites, violations } = commandSites();

  it("rejects indirect IPC even if the command name occurs in a string", () => {
    const sample = ts.createSourceFile(
      path.join(ROOT, "src/lib/api/sample.ts"),
      [
        'import { invoke as send } from "@tauri-apps/api/core";',
        'const alias = send; alias("ghost");',
        "const escaped = { send };",
        'const socket = { send() {} }; socket.send("unrelated");',
        'function useSocket(send: Function) { send("shadow"); }',
        'send("reachable");',
        'const native = import("@tauri-apps/api/core");',
      ].join("\n"),
      ts.ScriptTarget.Latest,
      true,
    );
    const result = commandSites([sample]);
    expect([...result.sites.keys()]).toEqual(["reachable"]);
    expect(result.violations).toEqual([
      "src/lib/api/sample.ts must call invoke directly",
      "src/lib/api/sample.ts must call invoke directly",
      "src/lib/api/sample.ts must import Tauri directly",
    ]);
  });

  it("keeps IPC in typed adapters and registers every command they call", () => {
    expect(violations).toEqual([]);
    expect([...sites.keys()].filter((cmd) => !registered.has(cmd))).toEqual([]);
  });

  it("registers only commands the frontend reaches through a used wrapper", () => {
    const index = identifiersByName(files);
    const unreached = [...registered].flatMap((command) => {
      const wrappers = (sites.get(command) ?? []).map(enclosingWrapper);
      const reached = wrappers.some(
        (wrapper) => wrapper === undefined || isReferenced(wrapper, index),
      );
      if (reached) return [];
      const via = wrappers.map(
        (w) => (w!.object ? `${w!.object}.` : "") + w!.name.text,
      );
      return [
        via.length ? `${command} (only via unused ${via.join(", ")})` : command,
      ];
    });
    expect(
      unreached,
      "These commands are registered in lib.rs generate_handler! but nothing under src/ reaches them: either no invoke calls them, or every function naming them is itself never used. Delete the command (and its registration and wrapper), or call it from the frontend.",
    ).toEqual([]);
  });
});
