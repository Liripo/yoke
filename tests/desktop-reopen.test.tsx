import { expect, open, test } from "nsh/test";

test("Dock reopen restores the macOS chat and its draft", async () => {
  const app = await open("../App.tsx", {
    platform: "macos",
    width: 1120,
    height: 760,
    modules: { "yoke/native": { setAppIcon: () => undefined } },
  });
  const main = app.window("main");
  await app.waitFor("id:composer");
  await app.type("id:composer", "unfinished draft");

  for (const reopen of [() => app.reopen(), () => app.host.send("reopen")]) {
    await app.press("id:open-settings");
    await app.waitUntil(() => app.window("settings").state()?.visible === true);
    await main.pressClose();
    await app.waitUntil(() => !main.state()?.visible && !app.window("settings").state()?.visible);
    await reopen();
    await app.waitUntil(() => main.state()?.visible === true);
    expect(app.value("id:composer")).toBe("unfinished draft");
  }
});
