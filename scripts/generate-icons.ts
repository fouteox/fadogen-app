import { $ } from "bun";
import { cp, mkdir, mkdtemp, readdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { PNG } from "pngjs";

const projectRoot = fileURLToPath(new URL("..", import.meta.url));

if (process.platform !== "darwin") {
  throw new Error("Icon generation requires macOS and Xcode 26 or later for Icon Composer assets.");
}
const version = await $`xcrun actool --version --output-format human-readable-text`.text();
if (Number(version.match(/short-bundle-version: (\d+)/)?.[1] ?? 0) < 26) {
  throw new Error("Select Xcode 26 or later with xcode-select before generating icons.");
}

const config = await Bun.file(new URL("../src-tauri/tauri.conf.json", import.meta.url)).json();
const output = await mkdtemp(join(tmpdir(), "fadogen-icons-"));
const icons = join(output, "icons");
const macos = join(output, "macos");
const tray = join(output, "tray");
try {
  await mkdir(macos);
  // Static exports use a tighter square frame; the animated SVG needs room for the full orbit.
  const artwork = await Bun.file(new URL("../src/assets/logo.svg", import.meta.url)).text();
  const staticArtwork = artwork.replace('viewBox="0 0 1254 1254"', 'viewBox="147 205 924 924"');
  if (staticArtwork === artwork) {
    throw new Error("The logo canvas changed; review the static icon frame before exporting.");
  }
  const staticSource = join(output, "app-icon.svg");
  const staticMaster = join(output, "app-icon");
  await Bun.write(staticSource, staticArtwork);
  // Rasterize once at high resolution, then use Tauri's alpha-aware downsampling for each size.
  await $`vp exec tauri icon ${staticSource} --png 2048 --output ${staticMaster}`.cwd(projectRoot);
  await $`vp exec tauri icon ${join(staticMaster, "2048x2048.png")} --output ${icons}`.cwd(
    projectRoot,
  );
  // Legacy iOS icons, including the App Store image, must be opaque RGB PNGs.
  for (const name of await readdir(join(icons, "ios"))) {
    if (!name.endsWith(".png")) continue;
    const path = join(icons, "ios", name);
    const image = PNG.sync.read(Buffer.from(await Bun.file(path).arrayBuffer()));
    await Bun.write(
      path,
      PNG.sync.write(image, { colorType: 2, bgColor: { red: 255, green: 255, blue: 255 } }),
    );
  }
  await $`vp exec tauri icon src/assets/logo.svg --png 2048 --output ${output}`.cwd(projectRoot);

  // Apple supplies the macOS mask, padding, materials and legacy renditions.
  const assetArguments = [
    "src/assets/Fadogen.icon",
    "--compile",
    macos,
    "--output-format",
    "human-readable-text",
    "--notices",
    "--warnings",
    "--output-partial-info-plist",
    join(macos, "info.plist"),
    "--app-icon",
    "Fadogen",
    "--include-all-app-icons",
    "--standalone-icon-behavior",
    "all",
    "--target-device",
    "mac",
    "--platform",
    "macosx",
    "--minimum-deployment-target",
    config.bundle.macOS.minimumSystemVersion,
  ];
  await $`xcrun actool ${assetArguments}`.cwd(projectRoot);
  await cp(join(macos, "Fadogen.icns"), join(icons, "icon.icns"));

  // Supersample the curves before alpha-aware downsampling to 18 points at Retina scale.
  await $`vp exec tauri icon src/assets/tray-icon.svg --png 144 --output ${tray}`.cwd(projectRoot);
  await $`vp exec tauri icon ${join(tray, "144x144.png")} --png 36 --output ${tray}`.cwd(
    projectRoot,
  );
  await cp(join(tray, "36x36.png"), join(icons, "tray-icon.png"));
  await cp(icons, join(projectRoot, "src-tauri/icons"), { recursive: true });
  await Bun.write(
    new URL("../public/logo.png", import.meta.url),
    Bun.file(join(output, "2048x2048.png")),
  );
  await Bun.write(
    new URL("../public/favicon.png", import.meta.url),
    Bun.file(join(icons, "32x32.png")),
  );
} finally {
  await rm(output, { recursive: true, force: true });
}
