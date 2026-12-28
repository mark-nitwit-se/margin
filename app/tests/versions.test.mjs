// Some versions are in more than one file, because no tool reads all of them from one place. They must be the same.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

const read = (name) => readFileSync(new URL(`../../${name}`, import.meta.url), 'utf8');

/** The one version that the pattern finds in the file. */
function version(name, pattern) {
  const found = [...read(name).matchAll(pattern)].map((m) => m[1]);
  assert.equal(new Set(found).size, 1, `${name} has one version for ${pattern}, not ${JSON.stringify(found)}`);
  return found[0];
}

test('Rust: rust-toolchain.toml and the Dockerfile', () => {
  assert.equal(version('Dockerfile', /^FROM rust:([\d.]+)-/gm), version('rust-toolchain.toml', /^channel = "([\d.]+)"$/gm));
});

test('Node: the workflow and the Dockerfile', () => {
  assert.equal(version('Dockerfile', /^FROM node:([\d.]+)-/gm), version('.github/workflows/ci.yml', /^ +node-version: ([\d.]+)$/gm));
});

test('PostgreSQL: the workflow and both Compose files', () => {
  const image = /^ +image: (postgres:\S+)$/gm;
  const own = version('docker-compose.yml', image);
  for (const name of ['docker-compose.dev.yml', '.github/workflows/ci.yml']) assert.equal(version(name, image), own, name);
});
