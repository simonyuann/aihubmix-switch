import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { parse } from "yaml";

interface Step {
  id?: string;
  if?: string;
  uses?: string;
  run?: string;
  env?: Record<string, string>;
  with?: Record<string, unknown>;
}
interface Job {
  if?: string;
  needs?: string;
  permissions?: Record<string, string>;
  steps: Step[];
  strategy?: {
    matrix: { include: { target: string; bundles: string }[] };
  };
}

const read = (file: string) =>
  readFileSync(path.resolve(__dirname, "../..", file), "utf8");

// This fork runs the complete suite on every PR. There is no upstream
// paths-filter or separate ci.yml to decide which native checks to run.
const workflow = parse(read(".github/workflows/build.yml")) as {
  on: {
    push: { branches: string[]; tags: string[] };
    pull_request: unknown;
    workflow_dispatch: unknown;
  };
  permissions: Record<string, string>;
  jobs: Record<"checks" | "bundle" | "release", Job>;
};
const { checks, bundle, release } = workflow.jobs;
const tagGuard = "startsWith(github.ref, 'refs/tags/')";
const command = (job: Job, text: string) => {
  const index = job.steps.findIndex((step) => step.run?.includes(text));
  expect(index, text).toBeGreaterThanOrEqual(0);
  return index;
};

describe("AIHub Switch continuous integration", () => {
  it("checks the same single config that each renderer tool discovers", () => {
    const files = readdirSync(path.resolve(__dirname, "../.."));
    const { include } = JSON.parse(read("tsconfig.node.json"));
    for (const tool of ["vite", "vitest"]) {
      const configs = files.filter((file) =>
        new RegExp(`^${tool}\\.config\\.[cm]?[jt]s$`).test(file),
      );
      expect(configs, tool).toHaveLength(1);
      expect(include).toContain(configs[0]);
    }
    const { scripts } = JSON.parse(read("package.json"));
    expect(scripts.typecheck).toContain("tsconfig.node.json");
  });

  it("checks pull requests, main and version tags without path filters", () => {
    expect(workflow.on).toHaveProperty("pull_request");
    expect(workflow.on).toHaveProperty("workflow_dispatch");
    expect(workflow.on.push.branches).toContain("main");
    expect(workflow.on.push.tags).toContain("v*");
    for (const event of [workflow.on.push, workflow.on.pull_request]) {
      expect(event ?? {}).not.toHaveProperty("paths");
      expect(event ?? {}).not.toHaveProperty("paths-ignore");
    }
    expect(checks.if).toBeUndefined();
    expect(checks.needs).toBeUndefined();
    expect(bundle.needs).toBe("checks");
    expect(bundle.if).toBe(
      tagGuard + " || github.event_name == 'workflow_dispatch'",
    );
  });

  it.each([
    "python -m unittest discover -s tests",
    "python -m unittest discover -s deploy/download-station",
    "pnpm install --frozen-lockfile",
    "pnpm typecheck",
    "pnpm test:unit",
    "--test tests/*.test.mjs tests/node/*.test.mjs",
    "pnpm build:renderer",
    "cargo fmt --manifest-path src-tauri/Cargo.toml --check",
    "cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets -- -D warnings",
    "cargo test --manifest-path src-tauri/Cargo.toml --locked",
  ])("always runs %s and propagates failures", (text) => {
    const step = checks.steps[command(checks, text)];
    expect(step.if).toBeUndefined();
    expect(step).not.toHaveProperty("continue-on-error", true);
    expect(step.run).not.toContain("|| true");
  });

  it("exercises terminal changes on each host without desktop or signing access", () => {
    const terminal = parse(read(".github/workflows/check-session-terminal.yml"));
    expect(terminal.permissions).toEqual({ contents: "read" });
    expect(terminal.on.pull_request.paths).toContain(
      "src-tauri/src/session_manager/terminal/**",
    );
    const job = terminal.jobs.terminal;
    expect(job.strategy.matrix.os).toEqual(
      expect.arrayContaining(["macos-latest", "ubuntu-latest", "windows-latest"]),
    );
    expect(job["runs-on"]).toBe("${{ matrix.os }}");
    const run = "cargo test --manifest-path tests/session-terminal-harness/Cargo.toml --locked";
    expect(job.steps[command(job, run)].run).toBe(run);
  });

  it("checks the tag against every application version before bundling", () => {
    const verify = checks.steps[command(checks, "GITHUB_REF_NAME")];
    expect(verify.if).toBe(tagGuard);
    for (const file of [
      "package.json",
      "src-tauri/tauri.conf.json",
      "src-tauri/Cargo.toml",
    ])
      expect(verify.run).toContain(file);
    const { version } = JSON.parse(read("package.json"));
    expect(JSON.parse(read("src-tauri/tauri.conf.json")).version).toBe(version);
    expect(read("src-tauri/Cargo.toml")).toContain(`version = "${version}"`);
    expect(read(`docs/releases/v${version}.md`)).toContain(version);
  });
});

describe("signed desktop releases", () => {
  it("keeps write access confined to tag release uploads", () => {
    expect(workflow.permissions).toEqual({ contents: "read" });
    for (const job of [checks, bundle]) {
      expect(job.permissions?.contents).not.toBe("write");
    }
    expect(release.permissions?.contents).toBe("write");
    expect(release.if).toBe(tagGuard);
    expect(release.needs).toBe("bundle");
  });

  it("builds all supported installers and both macOS architectures", () => {
    const targets = bundle.strategy!.matrix.include;
    expect(targets).toHaveLength(4);
    expect(
      Object.fromEntries(
        targets.map(({ target, bundles }) => [target, bundles]),
      ),
    ).toEqual({
      "aarch64-apple-darwin": "app,dmg",
      "x86_64-apple-darwin": "app,dmg",
      "x86_64-pc-windows-msvc": "nsis",
      "x86_64-unknown-linux-gnu": "deb,appimage",
    });
  });

  it("validates installed formats and native behavior before collecting updates", () => {
    const build = command(bundle, "pnpm tauri build");
    const sign = command(bundle, "pnpm tauri bundle");
    const format = command(bundle, "scripts/check-update-format.mjs");
    const collect = command(bundle, "scripts/collect-artifacts.mjs");
    const upload = bundle.steps.findIndex((s) =>
      s.uses?.startsWith("actions/upload-artifact@"),
    );
    expect(build).toBeLessThan(sign);
    expect(sign).toBeLessThan(format);
    expect(format).toBeLessThan(collect);
    expect(collect).toBeLessThan(upload);
    expect(bundle.steps[upload].with?.["if-no-files-found"]).toBe("error");
    for (const [text, condition] of [
      ["cargo test --release", "runner.os != 'Windows'"],
      ["scripts/test-windows.ps1", "runner.os == 'Windows'"],
    ]) {
      const index = command(bundle, text);
      expect(index).toBeGreaterThan(format);
      expect(index).toBeLessThan(collect);
      expect(bundle.steps[index].if).toBe(condition);
    }
  });

  it("uses updater signing only during bundling and collection", () => {
    const signing = bundle.steps.filter(
      (step) => step.env?.TAURI_SIGNING_PRIVATE_KEY,
    );
    expect(signing).toEqual([
      bundle.steps[command(bundle, "pnpm tauri bundle")],
      bundle.steps[command(bundle, "scripts/collect-artifacts.mjs")],
    ]);
    for (const step of signing) {
      for (const name of [
        "TAURI_SIGNING_PRIVATE_KEY",
        "TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
      ]) {
        expect(step.env?.[name]).toBe("${{ secrets." + name + " }}");
      }
    }
  });

  it("generates a manifest, uploads a draft and verifies its asset digests in order", () => {
    const generate = command(release, "scripts/generate-update-manifest.mjs");
    const upload = release.steps.findIndex((s) =>
      s.uses?.startsWith("softprops/action-gh-release@"),
    );
    const verify = command(release, "scripts/verify-release-assets.mjs");
    expect(generate).toBeLessThan(upload);
    expect(upload).toBeLessThan(verify);
    expect(release.steps[upload].with).toMatchObject({
      draft: true,
      fail_on_unmatched_files: true,
      files: "artifacts/*",
      body_path: "docs/releases/${{ github.ref_name }}.md",
    });
    expect(release.steps[verify].env?.RELEASE_ID).toBe(
      "${{ steps." + release.steps[upload].id + ".outputs.id }}",
    );
  });
});
