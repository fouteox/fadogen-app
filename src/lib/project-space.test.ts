import { expect, test } from "bun:test";
import { readProjectSpace, saveProjectSpace } from "./project-space";

test("a project keeps its choice while storage is unavailable and saves it on recovery", () => {
  const descriptor = Object.getOwnPropertyDescriptor(globalThis, "localStorage");
  const id = "unavailable-storage";
  localStorage.setItem("project-space:" + id, "development");
  try {
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      get() {
        throw new DOMException("Unavailable", "SecurityError");
      },
    });
    expect(readProjectSpace(id)).toBe("development");
    saveProjectSpace(id, "production");
    expect(readProjectSpace("other")).toBe("development");
  } finally {
    if (descriptor) Object.defineProperty(globalThis, "localStorage", descriptor);
    else Reflect.deleteProperty(globalThis, "localStorage");
  }
  expect(readProjectSpace(id)).toBe("production");
  saveProjectSpace(id, "production");
  expect(localStorage.getItem("project-space:" + id)).toBe("production");
  localStorage.removeItem("project-space:" + id);
  expect(readProjectSpace(id)).toBe("development");
});
