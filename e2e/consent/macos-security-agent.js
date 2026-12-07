// Answers the authorization dialogs of SecurityAgent in the user's stead,
// for the whole job of a disposable runner: macOS asks for credentials
// before an authority gains trust in the user's domain, where the app
// records the one it creates. The workflow adds an administrator and runs
// this script with its name and password through osascript, which the
// runner image lets drive other applications through accessibility.
//
// Usage: osascript -l JavaScript macos-security-agent.js <admin> <password>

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

// What the dialog says, which tells one dialog from another: they are all
// untitled.
function wording(elements) {
  return elements
    .filter((element) => role(element) === "AXStaticText")
    .map((element) => element.name())
    .join(" ");
}

// The fields and buttons may sit in groups of the window, so the whole tree
// is searched. A secure field may ignore a value set through accessibility,
// so the attempts alternate with typing the credentials in.
function answer(agent, window, elements, user, password, attempt) {
  const typing = attempt % 2 === 1;
  const events = Application("System Events");
  for (const field of elements.filter((element) => role(element) === "AXTextField")) {
    const text = field.subrole() === "AXSecureTextField" ? password : user;
    if (typing) {
      agent.frontmost = true;
      field.focused = true;
      events.keystroke("a", { using: "command down" });
      events.keystroke(text);
    } else {
      field.value = text;
    }
  }
  const button = confirmButton(window, elements);
  if (button === undefined) {
    return "no button to press";
  }
  button.click();
  return `pressed ${button.name()} after ${typing ? "typing" : "setting"} the credentials`;
}

// eslint-disable-next-line no-unused-vars
function run(argv) {
  const [user, password] = argv;
  const events = Application("System Events");
  const seen = new Set();
  let attempt = 0;
  for (;;) {
    try {
      const agents = events.processes.whose({ name: "SecurityAgent" })();
      for (const agent of agents) {
        for (const window of agent.windows()) {
          const elements = window.entireContents();
          const said = wording(elements);
          if (!seen.has(said)) {
            seen.add(said);
            console.log(`dialog:\n${describe(window)}`);
          }
          const pressed = answer(agent, window, elements, user, password, attempt);
          console.log(`${new Date().toISOString()} ${pressed}`);
          attempt += 1;
          delay(2);
        }
      }
    } catch (error) {
      console.log(`${new Date().toISOString()} ${error}`);
    }
    delay(0.5);
  }
}
