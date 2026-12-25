import { readFileSync } from "node:fs";
import path from "node:path";
import ts from "typescript";
import { describe, expect, it } from "vitest";

const root = path.resolve(__dirname, "../..");
const read = (file: string) => readFileSync(path.join(root, file), "utf8");

function capture(source: string, pattern: RegExp) {
  const match = source.match(pattern);
  if (!match) throw new Error("Missing AIHub dispatch pattern " + pattern);
  return match[1];
}

// Scope the Rust checks to real function bodies. Tests, error messages and
// session bookkeeping also contain command names, but do not handle them.
function rust(module: string, name = "dispatch") {
  const source = read("src-tauri/src/aihubmix/" + module + ".rs");
  const fn = new RegExp(
    "^([ \\t]*)(?:pub(?:\\(\\w+\\))? )?(?:async )?fn " +
      name +
      "\\b[\\s\\S]*?^\\1\\}",
    "m",
  );
  const body = source.match(fn)?.[0];
  if (!body) throw new Error("Missing " + module + "::" + name);
  return body.replace(/^\s*\/\/.*$/gm, "");
}

const literals = (text: string) =>
  [...text.matchAll(/"([^"]+)"/g)].map((m) => m[1]);

function operations(text: string) {
  return [
    ...text.matchAll(
      /\bcommand\s*==\s*("[^"]+")|\bmatches!\(\s*command(?:\.as_str\(\))?,\s*([^)]+)\)/g,
    ),
  ].flatMap((m) => literals(m[1] ?? m[2]));
}

function branches(body: string) {
  return [...body.matchAll(/^    if ([^{]+)\{([\s\S]*?)^    \}/gm)].map(
    ([, condition, code]) => ({
      condition,
      code,
      names: operations(condition),
    }),
  );
}

// Read wire names and scalar conversions, including the optional keyId
// that is checked for null before being read as an integer.
function fields(code: string) {
  const result = new Map<string, string>();
  for (const [, key, conversion] of code.matchAll(
    /\b(?:string\(&?input,\s*|(?:input|payload)(?:\[|\.get\())"(\w+)"[\])]\s*(\.as_[iuf]64|\.as_bool|==\s*true)?/g,
  )) {
    if (conversion?.endsWith("64")) result.set(key, "number");
    else if (conversion) result.set(key, "boolean");
    else if (!result.has(key)) result.set(key, "string");
  }
  return result;
}

type Handlers = Map<string, ReturnType<typeof fields>>;

function matchArms(code: string) {
  const body = capture(code, /match command \{([\s\S]*?)^        \}/m);
  const arms = body.split(/^ {12}(["_][\s\S]*?)\s*=>/m);
  const result: Handlers = new Map();
  for (let i = 1; i < arms.length; i += 2) {
    expect(arms[i]).toMatch(/^(?:_|"[^"]+"(?:\s*\|\s*"[^"]+")*)$/);
    const handler = arms[i + 1];
    const draft = handler.includes("draft::build(")
      ? rust("draft", "build")
      : "";
    for (const name of literals(arms[i])) {
      const keys = fields(handler + draft);
      // The shared arm only reads remembered credentials during login.
      if (name === "register") {
        keys.delete("remember");
        keys.delete("useSavedPassword");
      }
      result.set(name, keys);
    }
  }
  return result;
}

function toolHandlers() {
  const tools = rust("tools");
  const [early, cards] = tools.split(/(?=^    let requested_id =)/m);
  const common = early.split(/^    if command/m)[0];
  const result: Handlers = new Map();
  const image = rust("image_models");
  for (const { names, code } of branches(early)) {
    for (const name of names) {
      const savesImage =
        code.includes("image_models::dispatch") &&
        operations(image).includes(name);
      const keys = fields(common + code + (savesImage ? image : ""));
      // Only creation consumes the group in the shared card listing arm.
      if (name === "tool-cards") keys.delete("groupId");
      result.set(name, keys);
    }
  }
  // Removal can start the replacement internally, without taking its keyId.
  const [target, remove, select] = cards.split(
    /^    if removing \{([\s\S]*?)^    \}/m,
  );
  for (const name of new Set(operations(cards))) {
    const body = operations(target).includes(name) ? remove : select;
    result.set(name, fields(common + target + body));
  }
  return result;
}

const router = rust("mod", "aihubmix_dispatch");
const [beforeSession, afterSession] = router.split(
  "crate::product_policy::require_session()?",
);
const publicHandlers: Handlers = new Map();
for (const { names, code } of branches(beforeSession)) {
  if (!code.includes("return ")) continue;
  for (const name of names)
    publicHandlers.set(name, fields(code.replace(/\bv\[/g, "payload[")));
}

function nativeHandlers() {
  const service = matchArms(rust("service"));
  const tools = toolHandlers();
  const payments = matchArms(rust("payments", "run"));
  // Creation bypasses Session::run and has its own order lock.
  const create = capture(
    rust("payments"),
    /None if command == "([^"]+)" => match session\.create_order/,
  );
  payments.set(create, fields(rust("payments", "create_order")));

  const routes = branches(afterSession);
  const toolRoute = routes.find((r) => r.code.includes("tools::dispatch("))!;
  const paymentRoute = routes.find((r) =>
    r.code.includes("payments::dispatch("),
  )!;
  const prefix = capture(
    paymentRoute.condition,
    /command\.starts_with\("([^"]+)"\)/,
  );
  expect(new Set(toolRoute.names)).toEqual(new Set(tools.keys()));
  expect(new Set(paymentRoute.names)).toEqual(
    new Set([...payments.keys()].filter((name) => !name.startsWith(prefix))),
  );
  for (const code of [toolRoute.code, paymentRoute.code])
    expect(code).toMatch(/&command,\s*payload\.unwrap_or\(Value::Null\)/);
  expect(afterSession).toMatch(
    /\.dispatch\(\s*&command,\s*payload\.unwrap_or\(Value::Null\)/,
  );
  // No native-only operations. auth-settings is handled both before the
  // session check and by Backend, so count its identical contract once.
  expect(service.get("auth-settings")).toEqual(
    publicHandlers.get("auth-settings"),
  );
  expect(service.delete("auth-settings")).toBe(true);
  const entries = [...service, ...tools, ...payments, ...publicHandlers];
  const handlers = new Map(entries);
  expect(handlers.size).toBe(entries.length);
  for (const name of handlers.keys())
    if (name.startsWith(prefix)) expect(payments.has(name), name).toBe(true);
  // Routing checks and bookkeeping cannot introduce or retain orphan commands.
  for (const name of operations(router))
    expect(handlers.has(name), name).toBe(true);
  return handlers;
}

// Use the real signature in memory so Vitest exercises negative calls even
// when it transpiles tests without type checking. No JSX app graph is needed.
const fixture = ts.createSourceFile(
  path.join(root, "src/lib/api/dispatch.fixture.ts").split(path.sep).join("/"),
  `import { dispatch } from "./aihubmix";
  dispatch("auth-reset-proxy");
  dispatch("auth-set-follow-system", { enabled: false });
  dispatch("login", { email: "", remember: true, useSavedPassword: true });
  dispatch("register", { email: "", password: "" });
  dispatch("create-key", { groupId: 1 });
  const card = { app: "codex", providerId: "id" } as const;
  dispatch("start-tool-card", card);
  dispatch("save-tool-key", { ...card, keyId: null });
  dispatch("remove-tool-card", { ...card, groupId: 1 });
  dispatch("set-codex-connection", { ...card, providerId: null, direct: false });
  dispatch("set-tool-image-model", { ...card, groupId: 1, model: null });
  dispatch("payment-create", { amount: "12.30", method: "alipay" });
  // @ts-expect-error an unknown command has no catch-all overload
  dispatch("unregistered");
  // @ts-expect-error null is sent by the adapter, never by the caller
  dispatch("auth-reset-proxy", null);
  // @ts-expect-error no arguments means no empty object either
  dispatch("keys", {});
  // @ts-expect-error a preference update needs a boolean
  dispatch("auth-set-follow-system", { enabled: 1 });
  // @ts-expect-error forgetting the payload
  dispatch("models");
  // @ts-expect-error the requested key id is required
  dispatch("get-key", {});
  // @ts-expect-error password reuse needs explicit consent
  dispatch("login", { email: "", useSavedPassword: true });
  // @ts-expect-error direct mode still requires an explicit binding or null
  dispatch("set-codex-connection", { app: "codex", direct: true });
  // @ts-expect-error clearing the image model requires an explicit null
  dispatch("set-tool-image-model", { ...card, groupId: 1 });
  // @ts-expect-error payment amount must preserve the decimal text
  dispatch("payment-create", { amount: 12.30, method: "alipay" });
  declare const operation: "payment-create" | "payment-order";
  // @ts-expect-error the payload must be valid for the selected operation
  dispatch(operation, { id: 1 });`,
  ts.ScriptTarget.Latest,
);

const options: ts.CompilerOptions = {
  strict: true,
  types: [],
  target: ts.ScriptTarget.ES2022,
  module: ts.ModuleKind.ESNext,
  moduleResolution: ts.ModuleResolutionKind.Bundler,
  lib: ["lib.es2022.d.ts"],
};
const host = ts.createCompilerHost(options);
const program = ts.createProgram([fixture.fileName], options, {
  ...host,
  getSourceFile: (name, ...args) =>
    name === fixture.fileName ? fixture : host.getSourceFile(name, ...args),
});

describe("AIHub platform IPC", () => {
  it("matches native operations and request fields in both directions", () => {
    const api = program.getSourceFile(
      path.join(root, "src/lib/api/aihubmix.ts"),
    )!;
    const commands = api.statements.find(
      (s) => ts.isTypeAliasDeclaration(s) && s.name.text === "Commands",
    )!;
    const checker = program.getTypeChecker();
    const scalars = [
      checker.getStringType(),
      checker.getNumberType(),
      checker.getBooleanType(),
    ];
    const requests: Handlers = new Map();
    for (const op of checker.getTypeAtLocation(commands).getProperties()) {
      const command = checker.getTypeOfSymbolAtLocation(op, commands);
      const request = checker.getTypeOfSymbolAtLocation(
        command.getProperty("request")!,
        commands,
      );
      const keys = new Map<string, string>();
      for (const prop of request.getProperties()) {
        const value = checker
          .getTypeOfSymbolAtLocation(prop, commands)
          .getNonNullableType();
        const scalar = scalars.find((t) =>
          checker.isTypeAssignableTo(value, t),
        );
        expect(
          value.flags & (ts.TypeFlags.Any | ts.TypeFlags.Never),
          op.name + "." + prop.name,
        ).toBe(0);
        keys.set(prop.name, checker.typeToString(scalar ?? value));
      }
      if (!keys.size) expect(request.flags, op.name).toBe(ts.TypeFlags.Null);
      requests.set(op.name, keys);
    }
    const native = nativeHandlers();
    expect([...requests.keys()].sort()).toEqual([...native.keys()].sort());
    for (const [name, keys] of native)
      expect(requests.get(name), name).toEqual(keys);
  });

  it("accepts optional fields and rejects missing, extra or mismatched payloads", () => {
    const errors = [
      ...program.getSyntacticDiagnostics(fixture),
      ...program.getSemanticDiagnostics(fixture),
    ];
    expect(ts.formatDiagnostics(errors, host)).toBe("");
  });

  it("keeps sign-in recovery public and legacy handlers gated", () => {
    const login = ts.createSourceFile(
      "LoginPage.tsx",
      read("src/components/aihubmix/LoginPage.tsx"),
      ts.ScriptTarget.Latest,
      true,
    );
    // Account/session lifecycle commands and the explicitly public diagnostic
    // aren't direct calls from LoginPage. Support contact stays private.
    const allowed = new Set([
      "login",
      "register",
      "session",
      "state",
      "registration-diagnostics",
    ]);
    function visit(node: ts.Node) {
      if (
        ts.isCallExpression(node) &&
        node.expression.getText(login) === "dispatch"
      ) {
        const arg = node.arguments[0];
        if (!ts.isStringLiteral(arg))
          throw new Error("Unknown login operation");
        allowed.add(arg.text);
      }
      ts.forEachChild(node, visit);
    }
    visit(login);
    const exemptions = capture(
      beforeSession,
      /product_policy::active\(\)\s*&& !matches!\(\s*command\.as_str\(\),([^)]+)\)/,
    );
    expect(
      new Set([...publicHandlers.keys(), ...literals(exemptions)]),
    ).toEqual(allowed);

    // Product policy restricts these actual Backend operations.
    const restricted = capture(
      rust("service"),
      /product_policy::active\(\)\s*&& matches!\(\s*command,([^)]+)\)\s*\{\s*return Err/,
    );
    expect(literals(restricted).sort()).toEqual([
      "legacy-import",
      "open-legacy-backups",
      "remove-local-key",
      "save-key",
      "set-base",
    ]);
    const service = matchArms(rust("service"));
    for (const name of literals(restricted)) {
      expect(service.has(name), name).toBe(true);
      expect(allowed.has(name), name).toBe(false);
    }
  });
});
