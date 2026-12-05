import { host, Storage } from "nsh";
import { Conversation } from "yoke/native";
import type { RecentSession, TurnResult } from "yoke/native";

export interface NotificationFixtureState {
  sendPrompts: string[];
  recentRequests: number;
  openedSessionIds: (string | null | undefined)[];
  interrupts: number;
  pendingRecentCount: number;
  hasPendingTurn: boolean;
}

const state: NotificationFixtureState = {
  sendPrompts: [], recentRequests: 0, openedSessionIds: [], interrupts: 0,
  pendingRecentCount: 0, hasPendingTurn: false,
};
let pendingTurn: { resolve: (result: TurnResult) => void; reject: (error: Error) => void } | undefined;
let deferRecent = false;
let pendingRecent: ((recent: RecentSession[]) => void)[] = [];

function publish() {
  // Headless Storage stays in memory; publishing needs no host capabilities.
  void Storage.setItem("yoke.test.state", JSON.stringify(state));
}

// NSH 0.8.0's modules overrides accept Export.member, but do not traverse a
// native class's prototype. Patch only native methods in this test app's VM;
// every component and window still comes from the production App.tsx.
Object.assign(Conversation.prototype, {
  project: () => ({ name: "Notification test", path: ".", displayPath: "." }),
  listProjects: async () => ({ active: [], archived: [] }),
  listSessions: async () => [],
  listRecentSessions: () => {
    state.recentRequests += 1;
    if (!deferRecent) {
      publish();
      return Promise.resolve([]);
    }
    return new Promise<RecentSession[]>((resolve) => {
      pendingRecent.push(resolve);
      state.pendingRecentCount = pendingRecent.length;
      publish();
    });
  },
  openSession: async (id?: string | null) => {
    state.openedSessionIds.push(id);
    publish();
    return { messages: [] };
  },
  fetchModels: async () => ({ models: [{ model: "notification-test" }] }),
  listSkills: () => [],
  interrupt: () => {
    state.interrupts += 1;
    publish();
    return true;
  },
  send: (prompt: string) => new Promise<TurnResult>((resolve, reject) => {
    state.sendPrompts.push(prompt);
    state.hasPendingTurn = true;
    pendingTurn = { resolve, reject };
    publish();
  }),
});

host.on("yoke.test.reply", (data) => {
  const pending = pendingTurn;
  if (!pending) throw new Error("notification fixture has no pending turn");
  pendingTurn = undefined;
  state.hasPendingTurn = false;
  pending.resolve({ tools: [], trace: [], ...(data as Partial<TurnResult>) });
  publish();
});
host.on("yoke.test.reject", (data) => {
  const pending = pendingTurn;
  if (!pending) throw new Error("notification fixture has no pending turn");
  pendingTurn = undefined;
  state.hasPendingTurn = false;
  pending.reject(new Error(String(data)));
  publish();
});
host.on("yoke.test.deferRecent", () => { deferRecent = true; });
host.on("yoke.test.resolveRecent", (data) => {
  const pending = pendingRecent;
  pendingRecent = [];
  deferRecent = false;
  state.pendingRecentCount = 0;
  for (const resolve of pending) resolve(data as RecentSession[]);
  publish();
});
