import { expect, test } from "bun:test";
import { readdir } from "node:fs/promises";
import { PNG } from "pngjs";

test("legacy iOS app icons have no alpha channel, including the App Store image", async () => {
  const directory = new URL("../src-tauri/icons/ios/", import.meta.url);
  const files = (await readdir(directory)).filter((file) => file.endsWith(".png"));
  expect(files).toContain("AppIcon-512@2x.png");

  for (const file of files) {
    const image = PNG.sync.read(
      Buffer.from(await Bun.file(new URL(file, directory)).arrayBuffer()),
    );
    expect({ file, alpha: image.alpha }).toEqual({ file, alpha: false });
  }
});
