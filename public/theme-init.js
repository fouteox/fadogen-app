(function () {
  var t = localStorage.getItem("fadogen-theme");
  var isLight =
    t === "light" || (t !== "dark" && !window.matchMedia("(prefers-color-scheme: dark)").matches);
  if (isLight) {
    document.documentElement.classList.remove("dark");
    document.documentElement.classList.add("light");
    document.documentElement.style.backgroundColor = "";
    document.documentElement.style.colorScheme = "light";
  }
})();
