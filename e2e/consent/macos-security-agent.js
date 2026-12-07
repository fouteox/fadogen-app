// Answers the authorization dialogs of SecurityAgent in the user's stead,
// for the whole job of a disposable runner: macOS asks for the account's
// password before an authority gains trust in the user's domain, where the
// app records the one it creates. The workflow sets that password and runs
// this script with osascript, which the runner image lets drive other
// applications through accessibility.
//
// Usage: osascript -l JavaScript macos-security-agent.js <user> <password>

/* global Application, delay */

function describe(window) {
  const lines = [];
  for (const element of window.entireContents()) {
    const read = (property) => {
      try {
        return element[property]();
      } catch {
        return "";
      }
    };
    lines.push(
      `  ${read("role")} ${read("subrole")} name=${JSON.stringify(read("name"))} ` +
        `description=${JSON.stringify(read("description"))}`,
    );
  }
  return lines.join("\n");
}

// What a user declines a dialog with, never pressed here.
const DECLINE = ["Cancel", "Deny", "Don't Allow"];

/** The button Return would press, else the first one that does not decline. */
function confirmButton(window, elements) {
  try {
    const button = window.attributes.byName("AXDefaultButton").value();
    // Resolving the name throws when the window has no default button.
    button.name();
    return button;
  } catch {
    return elements.find(
      (element) => role(element) === "AXButton" && !DECLINE.includes(element.name()),
    );
  }
}

function role(element) {
  try {
    return element.role();
  } catch {
    return "";
  }
}

// The fields and buttons may sit in groups of the window, so the whole tree
// is searched.
function answer(window, user, password) {
  const elements = window.entireContents();
  for (const field of elements.filter((element) => role(element) === "AXTextField")) {
    if (field.subrole() === "AXSecureTextField") {
      field.value = password;
    } else if (!field.value()) {
      field.value = user;
    }
  }
  const button = confirmButton(window, elements);
  if (button === undefined) {
    return "no button to press";
  }
  button.click();
  return `pressed ${button.name()}`;
}

// eslint-disable-next-line no-unused-vars
function run(argv) {
  const [user, password] = argv;
  const events = Application("System Events");
  const seen = new Set();
  for (;;) {
    try {
      const agents = events.processes.whose({ name: "SecurityAgent" })();
      for (const agent of agents) {
        for (const window of agent.windows()) {
          const title = window.name() ?? "";
          if (!seen.has(title)) {
            seen.add(title);
            console.log(`dialog ${JSON.stringify(title)}:\n${describe(window)}`);
          }
          console.log(`${new Date().toISOString()} ${answer(window, user, password)}`);
          delay(2);
        }
      }
    } catch (error) {
      console.log(`${new Date().toISOString()} ${error}`);
    }
    delay(0.5);
  }
}
