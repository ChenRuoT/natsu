import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { stat, writeFile } from "node:fs/promises";
import { basename, resolve } from "node:path";
import { pathToFileURL } from "node:url";

/**
 * Computes the lowercase hex SHA-256 digest of a file using streaming I/O.
 */
export async function sha256File(filePath) {
  const info = await stat(filePath);
  if (!info.isFile()) {
    throw new Error(`Not a regular file: ${filePath}`);
  }
  return await new Promise((resolveHash, rejectHash) => {
    const hash = createHash("sha256");
    const stream = createReadStream(filePath);
    stream.on("data", (chunk) => hash.update(chunk));
    stream.on("error", rejectHash);
    stream.on("end", () => resolveHash(hash.digest("hex")));
  });
}

/**
 * Generates a GNU coreutils / shasum-compatible SHA256SUMS manifest
 * (`<hex>  <filename>\n`) sorted deterministically by basename.
 */
export async function generateChecksums(filePaths) {
  if (!Array.isArray(filePaths) || filePaths.length === 0) {
    throw new Error("Expected at least one file path to checksum");
  }
  const seen = new Set();
  const entries = [];
  for (const filePath of filePaths) {
    const name = basename(filePath);
    if (!name || name === "." || name === "..") {
      throw new Error(`Invalid file path: ${filePath}`);
    }
    if (seen.has(name)) {
      throw new Error(`Duplicate artifact filename: ${name}`);
    }
    seen.add(name);
    const digest = await sha256File(filePath);
    entries.push({ name, digest });
  }
  entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  return entries.map(({ digest, name }) => `${digest}  ${name}\n`).join("");
}

/**
 * Generates and writes a SHA256SUMS manifest to `outputPath`.
 */
export async function writeChecksumsFile(outputPath, filePaths) {
  if (!outputPath) {
    throw new Error("Expected an output path for SHA256SUMS");
  }
  const content = await generateChecksums(filePaths);
  await writeFile(outputPath, content, "utf8");
  return content;
}

function parseCliArgs(argv) {
  let outputPath = "";
  const files = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--output" || arg === "-o") {
      outputPath = argv[++i] ?? "";
      if (!outputPath) {
        throw new Error(`Missing value for ${arg}`);
      }
    } else if (arg.startsWith("--output=")) {
      outputPath = arg.slice("--output=".length);
      if (!outputPath) {
        throw new Error("Missing value for --output");
      }
    } else if (arg === "--") {
      files.push(...argv.slice(i + 1));
      break;
    } else if (arg.startsWith("-")) {
      throw new Error(`Unknown option: ${arg}`);
    } else {
      files.push(arg);
    }
  }
  if (!outputPath || files.length === 0) {
    throw new Error(
      "Usage: node scripts/release-checksums.mjs --output <SHA256SUMS> <file...>",
    );
  }
  return { outputPath, files };
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  const { outputPath, files } = parseCliArgs(process.argv.slice(2));
  await writeChecksumsFile(outputPath, files);
}
