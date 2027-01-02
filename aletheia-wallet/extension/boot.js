// The extension has one document, index.html, and the router reads the path. This gives it the path
// it should begin with, before the router starts. Only the extension itself can open this document.
(function () {
  var go = new URLSearchParams(location.search).get("go") || "/unlock";
  history.replaceState(null, "", go.charAt(0) === "/" && go.charAt(1) !== "/" ? go : "/unlock");
  // A path such as /send is no file here, so reloading it would fail. Begin again instead, locked.
  addEventListener("keydown", function (event) {
    var reload = event.key === "F5" || ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "r");
    if (!reload) return;
    event.preventDefault();
    location.replace("/index.html");
  });
})();
