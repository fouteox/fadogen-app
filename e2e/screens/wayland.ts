import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { browser } from "@wdio/globals";
import { OUTPUT } from "../paths.ts";

type Rect = { x: number; y: number; width: number; height: number };
type SwayNode = {
  name: string;
  type: string;
  focused: boolean;
  rect: Rect;
  shell?: string;
  nodes: SwayNode[];
  floating_nodes: SwayNode[];
};
const sway = (...args: string[]) =>
  execFileSync("swaymsg", ["-r", ...args], { encoding: "utf8", timeout: 10000 });
function children(tree: SwayNode): SwayNode[] {
  return [tree, ...tree.nodes.flatMap(children), ...tree.floating_nodes.flatMap(children)];
}

export async function wayland(screenshot: (name: string) => Promise<void>) {
  if (
    process.env.RUNNER_ENVIRONMENT !== "github-hosted" ||
    process.env.GITHUB_REF !== "refs/heads/codex/qa-multimon" ||
    process.env.FADOGEN_DISPOSABLE_E2E !== "1" ||
    !(await browser.execute(
      "return location.pathname==='/projects/manual-app' && !!document.querySelector('input[name=port][aria-invalid=true]')",
    ))
  )
    throw Error("Not the disposable project");
  const reports: unknown[] = [];
  const errors: string[] = [];
  async function verify(label: string, expected: string, count: number) {
    await delay(1450);
    const screenList = JSON.parse(sway("-t", "get_outputs")) as {
      name: string;
      active: boolean;
      scale: number;
      rect: Rect;
    }[];
    const active = screenList
      .filter((s) => s.active)
      .map(({ name, scale, rect }) => ({ name, scale, rect }));
    const tree = JSON.parse(sway("-t", "get_tree")) as SwayNode;
    let current = null;
    for (const node of tree.nodes.filter((n) => n.type === "output")) {
      const app = children(node).find((n) => n.name === "Fadogen");
      if (app)
        current = { output: node.name, focus: app.focused, rect: app.rect, shell: app.shell };
    }
    const observed = await browser.execute(`
     const port = document.querySelector('[name=port]');
     const dialog=document.querySelector('[role=dialog]');
     if(!port||!dialog)return JSON.stringify({missing:true});
     const message=document.getElementById(port.getAttribute("aria-errormessage"));
     const save=dialog.querySelector('button[type=submit]');
     const visible=e=>{
       if(!e)return false;
       const b=e.getBoundingClientRect();
       return b.left>=-1&&b.right<=innerWidth+1&&b.top>=-1&&b.bottom<=innerHeight+1&&b.width>5&&b.height>5&&e.contains(document.elementFromPoint(b.x+b.width/2,b.y+b.height/2));
     };
     return JSON.stringify({viewport:[innerWidth,innerHeight],scale:devicePixelRatio,foreground:document.hasFocus(),focus:document.activeElement===port,readable:[port,message,save].every(visible),draft:document.querySelector('[name=name]')?.value==='web'&&document.querySelector('[name=command]')?.value==='npm run dev'&&document.querySelector('[name=domain]')?.checked===true&&port.value===""&&port.getAttribute("aria-invalid")==="true"&&message?.textContent?.trim()==="Enter a whole number from 1 to 65535.",overflow:dialog.scrollWidth-dialog.clientWidth});
   `);
    if (typeof observed !== "string") throw Error("No display report");
    const web = JSON.parse(observed);
    const monitor = active.find((m) => m.name === expected);
    const m = monitor?.rect;
    const box = current?.rect;
    const inside =
      m &&
      box &&
      box.x >= m.x - 1 &&
      box.y >= m.y - 1 &&
      box.x + box.width <= m.x + m.width + 1 &&
      box.y + box.height <= m.y + m.height + 1;
    const pass =
      inside &&
      current?.output === expected &&
      current?.shell === "xdg_shell" &&
      current?.focus &&
      active.length === count &&
      web.scale === monitor?.scale &&
      web.foreground &&
      web.focus &&
      web.draft &&
      web.readable &&
      web.overflow <= 1;
    const report = { label, active, current, inside, web, pass };
    reports.push(report);
    if (!pass) errors.push(label);
    console.info("DISPLAY_REPORT " + JSON.stringify(report));
    writeFileSync(
      path.join(OUTPUT, "displays.json"),
      JSON.stringify({ shots: reports, errors }, null, 2),
    );
    await screenshot("wayland-" + label);
  }
  const before = await browser.execute(
    "return JSON.stringify([document.hasFocus(),document.activeElement?.name])",
  );
  console.info("SEAT before", before);
  execFileSync("wtype", ["-k", "Tab"], { timeout: 5000 });
  await delay(500);
  const tab: unknown = await browser.execute("return document.activeElement?.name");
  console.info("SEAT Tab", tab);
  if (tab === "domain") {
    execFileSync("wtype", ["-M", "shift", "-k", "Tab", "-m", "shift"], { timeout: 5000 });
    await delay(500);
  } else errors.push("native-tab");
  const move = (target: string) =>
    sway(
      '[title="^Fadogen$"] floating enable, move container to output ' +
        target +
        ", move position center, focus",
    );
  move("HEADLESS-1");
  await verify("primary", "HEADLESS-1", 2);
  move("HEADLESS-2");
  await verify("hidpi", "HEADLESS-2", 2);
  move("HEADLESS-1");
  await verify("return", "HEADLESS-1", 2);
  move("HEADLESS-2");
  await verify("again", "HEADLESS-2", 2);
  sway("output HEADLESS-2 disable");
  await verify("unplug", "HEADLESS-1", 1);
  sway("output HEADLESS-2 enable");
  await delay(800);
  move("HEADLESS-2");
  await verify("reconnect", "HEADLESS-2", 2);
  move("HEADLESS-1");
  await verify("end", "HEADLESS-1", 2);
  if (errors.length) throw Error("Display mismatches: " + errors.join(", "));
}
