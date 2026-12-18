import { browser } from "@wdio/globals";
import { writeFileSync } from "node:fs";
import path from "node:path";
import { OUTPUT, SCREENSHOTS } from "../paths.ts";

export async function collectContrast(name: string) {
  const dark = await browser.execute("return document.documentElement.classList.contains('dark')");
  try {
    for (const theme of ["light", "dark"]) {
      await browser.execute(
        `document.documentElement.classList.toggle("dark",${theme === "dark"})`,
      );
      await browser.pause(650);
      const report: unknown = await browser.execute(`
 const ctx=document.createElement("canvas").getContext("2d");
 function luminance(){
   const [r,g,b] = ctx.getImageData(0,0,1,1).data;
   const lin = n => n<0.04045 ? n/12.92 : ((n+0.055)/1.055)**2.4;
   return 0.2126*lin(r/255)+0.7152*lin(g/255)+0.0722*lin(b/255)
 }
 const entries=[], skip=[];
 for(const node of document.querySelectorAll('main *,[role=dialog] *')){
   if(![...node.childNodes].some(n=>n.nodeType===3&&n.textContent.trim()) || node.closest(':disabled,[aria-disabled=true],.sr-only,[aria-hidden=true]'))continue
   const rect=node.getBoundingClientRect();
   if(rect.width<2||rect.height<2||rect.left>=innerWidth||rect.right<0)continue;
   const cs=getComputedStyle(node), parents=[];
   const label=node.tagName+"."+[...node.classList].slice(-3).join(".")
   for(let p=node;p;p=p.parentElement)parents.unshift(getComputedStyle(p))
   if(parents.some(p=>p.backgroundImage!=='none'||p.opacity!=='1'||p.visibility!=='visible')){skip.push(label);continue}
   ctx.fillStyle='white';ctx.fillRect(0,0,1,1)
   for(const p of parents){ctx.fillStyle=p.backgroundColor;ctx.fillRect(0,0,1,1)}
   const bg=luminance();ctx.fillStyle=cs.color;ctx.fillRect(0,0,1,1);const fg=luminance();
   const contrast=(Math.max(bg,fg)+0.05)/(Math.min(bg,fg)+0.05)
   const size=parseFloat(cs.fontSize)
   entries.push({label,contrast,pass:contrast>=(size>=24||size>=18.67&&parseFloat(cs.fontWeight)>=700?3:4.5)})
 }
 return JSON.stringify({entries,skip,width:innerWidth,height:innerHeight,dpr:devicePixelRatio,screenWidth:screen.width,screenHeight:screen.height});
`);
      if (typeof report === "string")
        writeFileSync(path.join(OUTPUT, "contrast-" + name + "-" + theme + ".json"), report);
      await browser.saveScreenshot(
        path.join(SCREENSHOTS, "qa-project-" + name + "-" + theme + ".png"),
      );
    }
  } finally {
    await browser.execute(`document.documentElement.classList.toggle("dark",${Boolean(dark)})`);
    await browser.pause(450);
  }
}
