import { expect, open, test } from "nsh/test";
import type { TurnResult } from "yoke/native";
import type { NotificationFixtureState } from "./notifications-native-fixture";

type CompletionNotification = { id: string; title: string; body: string };

function result(reply: string | null, sessionId: string): TurnResult {
  return { reply, sessionId, tools: [], trace: [] };
}

async function openChat() {
  const notifications: CompletionNotification[] = [];
  const initialState: NotificationFixtureState = {
    sendPrompts: [], recentRequests: 0, openedSessionIds: [], interrupts: 0,
    pendingRecentCount: 0, hasPendingTurn: false,
  };
  const app = await open("./notifications-app.tsx", {
    platform: "macos",
    width: 1120,
    height: 760,
    modules: {
      "yoke/native": {
        setAppIcon: async () => undefined,
        notifyTurnComplete: async (id: string, title: string, body: string) => {
          notifications.push({ id, title, body });
          return true;
        },
        // Values preserve synchronous getters; instance methods are patched by
        // the test-only entry before the unchanged production UI mounts.
        "Conversation.modelCatalog": {
          current: { model: "notification-test" },
          models: [{ model: "notification-test" }],
          providers: [],
        },
        "Conversation.modelReasoning": { levels: [], supported: false },
        "Conversation.providerSettings": { topLevelModels: [], providers: [] },
        "Conversation.promptHistory": [],
        "Conversation.rememberPrompt": [],
      },
    },
  });
  const state = () => JSON.parse(app.storage()["yoke.test.state"] ?? JSON.stringify(initialState)) as NotificationFixtureState;
  const main = app.window("main");
  await app.waitFor("id:composer");
  await app.waitUntil(() => app.enabled("id:composer") && state().recentRequests > 0);
  expect(main.state()?.visible).toBe(true);
  expect(main.state()?.focused).toBe(true);

  async function submit(prompt: string) {
    const next = state().sendPrompts.length;
    await app.type("id:composer", prompt);
    await app.submit("id:composer");
    await app.waitUntil(() => state().sendPrompts.length === next + 1 && state().hasPendingTurn);
    expect(state().sendPrompts[next]).toBe(prompt);
    return {
      resolve: (value: TurnResult) => app.host.send("yoke.test.reply", value),
      reject: (error: Error) => app.host.send("yoke.test.reject", error.message),
    };
  }

  async function hide() {
    await main.pressClose();
    await app.waitUntil(() => main.state()?.visible === false);
    expect(main.state()?.focused).toBe(false);
  }

  return {
    app, main, notifications, submit, hide,
    get state() { return state(); },
    recentRequests: () => state().recentRequests,
    openedSessions: () => state().openedSessionIds.length,
  };
}

test("a background reply notifies once and its click restores the same chat", async () => {
  const chat = await openChat();
  const { app, main, notifications } = chat;
  const reply = await chat.submit("private prompt token S3CRET");
  await chat.hide();
  expect(notifications).toEqual([]);

  const recentBeforeReply = chat.recentRequests();
  await reply.resolve(result("private answer marker", "notification-success"));
  await app.waitUntil(() => notifications.length === 1 && chat.recentRequests() > recentBeforeReply);
  expect(notifications).toEqual([{
    id: "yoke-turn-notification-success",
    title: "Yoke 任务完成",
    body: "回复已就绪，请返回聊天查看。",
  }]);
  expect(main.state()?.visible).toBe(false);
  const recentRequests = chat.recentRequests();
  const openedSessions = chat.openedSessions();

  await app.host.send("yoke.notification-press", { id: notifications[0].id });
  await app.waitUntil(() => main.state()?.visible === true && main.state()?.focused === true);
  await app.waitFor("text:private answer marker");
  expect(chat.recentRequests()).toBe(recentRequests);
  expect(chat.openedSessions()).toBe(openedSessions);
  expect(notifications.length).toBe(1);
});

test("a foreground reply does not send a system notification", async () => {
  const chat = await openChat();
  const reply = await chat.submit("foreground private prompt");
  const recentBeforeReply = chat.recentRequests();
  await reply.resolve(result("foreground answer", "notification-foreground"));
  await chat.app.waitUntil(() => chat.recentRequests() > recentBeforeReply);
  await chat.app.waitFor("text:foreground answer");
  expect(chat.main.state()?.focused).toBe(true);
  expect(chat.notifications).toEqual([]);
});

test("a canceled background turn restores the draft without notifying", async () => {
  const chat = await openChat();
  const prompt = "canceled private prompt";
  const reply = await chat.submit(prompt);
  await chat.hide();
  const recentBeforeReply = chat.recentRequests();
  await reply.resolve(result(null, "notification-canceled"));
  await chat.app.waitUntil(() => chat.recentRequests() > recentBeforeReply);
  expect(chat.notifications).toEqual([]);
  expect(chat.main.state()?.visible).toBe(false);

  await chat.app.reopen();
  await chat.app.waitUntil(() => chat.app.enabled("id:composer"));
  expect(chat.app.value("id:composer")).toBe(prompt);
  await chat.app.waitFor("text:已停止，草稿已恢复。");
  expect(chat.notifications).toEqual([]);
});

test("a background failure sends a generic notification and keeps the draft", async () => {
  const chat = await openChat();
  const prompt = "failed private prompt";
  const reply = await chat.submit(prompt);
  await chat.hide();
  await reply.reject(new Error("private provider failure details"));
  await chat.app.waitUntil(() => chat.notifications.length === 1);
  const notification = chat.notifications[0];
  expect(notification.id.startsWith("yoke-turn-unsaved-")).toBe(true);
  expect(notification.title).toBe("Yoke 执行失败");
  expect(notification.body).toBe("本轮执行遇到错误，请返回聊天查看。");
  expect(chat.main.state()?.visible).toBe(false);

  await chat.app.reopen();
  await chat.app.waitUntil(() => chat.app.enabled("id:composer"));
  expect(chat.app.value("id:composer")).toBe(prompt);
  await chat.app.waitFor("text:无法发送消息。 private provider failure details");
  expect(chat.notifications.length).toBe(1);
});

test("stopping a turn treats a later transport rejection as cancellation", async () => {
  const chat = await openChat();
  const prompt = "stopped private prompt";
  const reply = await chat.submit(prompt);
  await chat.app.waitFor("id:stop-turn");
  await chat.app.press("id:stop-turn");
  await chat.app.waitUntil(() => !chat.app.enabled("id:stop-turn"));
  await chat.app.waitUntil(() => chat.state.interrupts === 1);
  await chat.app.waitFor("text:正在停止…");
  await chat.hide();

  await reply.reject(new Error("canceled transport"));
  await chat.app.host.send("yoke.test.flush");
  expect(chat.notifications).toEqual([]);
  expect(chat.main.state()?.visible).toBe(false);

  await chat.app.reopen();
  await chat.app.waitUntil(() => chat.app.enabled("id:composer"));
  expect(chat.app.value("id:composer")).toBe(prompt);
  await chat.app.waitFor("text:已停止，草稿已恢复。");
  expect(chat.app.texts().join("\n").includes("canceled transport")).toBe(false);
  expect(chat.notifications).toEqual([]);
});

test("a newer notification click invalidates an older pending lookup", async () => {
  const chat = await openChat();
  const reply = await chat.submit("keep the selected chat");
  await reply.resolve(result("selected chat remains", "notification-current"));
  await chat.app.waitFor("text:selected chat remains");
  const recentBeforeClick = chat.recentRequests();
  const openedBeforeClick = chat.openedSessions();

  await chat.app.host.send("yoke.test.deferRecent");
  await chat.app.host.send("yoke.notification-press", { id: "yoke-turn-notification-older" });
  await chat.app.waitUntil(() => chat.state.pendingRecentCount === 1 && chat.recentRequests() > recentBeforeClick);
  await chat.app.host.send("yoke.notification-press", { id: "yoke-turn-notification-current" });
  await chat.app.host.send("yoke.test.resolveRecent", [{
    id: "notification-older", title: "Older chat",
    // A real directory lets an unguarded stale lookup reach openSession;
    // a fabricated independent session would fail in the native constructor.
    project: { path: ".", name: "Notification test", displayPath: "." },
  }]);
  await chat.app.host.send("yoke.test.flush");

  expect(chat.openedSessions()).toBe(openedBeforeClick);
  await chat.app.waitFor("text:selected chat remains");
  expect(chat.main.state()?.focused).toBe(true);
  expect(chat.notifications).toEqual([]);
});
