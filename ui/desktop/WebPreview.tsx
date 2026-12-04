import { cleanup, effect, openUrl, signal, Text, View, WebView, type WebViewNavigation, type WebViewRef } from "nsh";

import { Button, IconButton } from "./shadcn/ui/button";
import { Input } from "./shadcn/ui/input";
import { ArrowLeft, ArrowRight, ExternalLink } from "./shadcn/ui/lib/icons";
import { WorkspaceRefresh } from "./GitPane";
import { desktopColors } from "./theme";
import { localPreviewUrl, loopbackHosts } from "./workspace-links";

const loadTimeoutMessage = "网页加载超时。请检查本地服务后刷新。";

export function WebPreview(props: { url?: string; onOpenUrl: (url: string) => void }) {
  const available = signal<boolean | undefined>(undefined);
  const draft = signal("");
  const current = signal<WebViewNavigation | undefined>(undefined);
  const loading = signal(false);
  const error = signal("");
  let view: WebViewRef | undefined;
  let editingAddress = false;

  void WebView.available().then(available.set, () => available.set(false));
  effect(() => {
    const url = props.url;
    editingAddress = false;
    draft.set(url ?? "");
    current.set(undefined);
    loading.set(!!url);
    error.set("");
  });
  effect(() => {
    if (!available() || !loading()) return;
    const timer = setTimeout(() => {
      loading.set(false);
      error.set(loadTimeoutMessage);
    }, 15_000);
    cleanup(() => clearTimeout(timer));
  });

  function load(address: string) {
    const url = localPreviewUrl(address);
    if (!url) {
      error.set("请输入本地开发地址，例如 localhost:3000。");
      return;
    }
    editingAddress = false;
    draft.set(url);
    error.set("");
    if (url === props.url) {
      loading.set(true);
      view?.load({ src: url });
    }
    else props.onOpenUrl(url);
  }

  function openInBrowser() {
    const url = localPreviewUrl(draft());
    if (!url) {
      error.set("请输入本地开发地址，例如 localhost:3000。");
      return;
    }
    error.set("");
    void openUrl(url).then(({ opened }) => {
      if (!opened) error.set("无法打开系统浏览器。");
    }, () => error.set("无法打开系统浏览器。"));
  }

  return (
    <View class="min-h-0 min-w-0 flex-1">
      <View class="shrink-0 flex-row flex-wrap items-center gap-1 border-b p-2" style={{ borderColor: desktopColors.rule }}>
        <If when={available()}>
          <IconButton icon={ArrowLeft} size="sm" accessibilityLabel="后退" tooltip="后退"
            disabled={!current()?.canGoBack} onPress={() => view?.goBack()} />
          <IconButton icon={ArrowRight} size="sm" accessibilityLabel="前进" tooltip="前进"
            disabled={!current()?.canGoForward} onPress={() => view?.goForward()} />
          <IconButton icon={WorkspaceRefresh} size="sm" accessibilityLabel="刷新" tooltip="刷新"
            disabled={!props.url} onPress={() => { loading.set(true); error.set(""); view?.reload(); }} />
        </If>
        <Input testID="web-preview-address" class="min-w-24 flex-1" accessibilityLabel="本地开发地址"
          placeholder="localhost:3000" value={draft()} autoCorrect={false} autoCapitalize="none"
          onChange={({ value }) => { editingAddress = true; draft.set(value); }} submitBehavior="submit"
          onSubmit={({ text }) => available() === false ? openInBrowser() : load(text)} />
        <If when={available()}>
          <Button size="sm" variant="ghost" onPress={() => load(draft())}>打开</Button>
        </If>
        <IconButton icon={ExternalLink} size="sm" accessibilityLabel="在系统浏览器打开" tooltip="在系统浏览器打开"
          testID="web-preview-external" disabled={!draft().trim()} onPress={openInBrowser} />
      </View>
      <If when={error()}>
        <Text role="alert" class="px-3 py-2 text-xs text-destructive">{error()}</Text>
      </If>
      <If when={available() === false}>
        <Text class="px-3 py-3 text-sm text-muted-foreground">请在系统浏览器中打开本地开发地址。</Text>
      </If>
      <If when={available() && !props.url}>
        <Text class="px-3 py-3 text-sm text-muted-foreground">输入本地开发地址以预览网页。</Text>
      </If>
      <If when={available() && props.url}>
        <If when={loading()}>
          <Text class="px-3 py-2 text-xs text-muted-foreground" accessibilityLiveRegion="polite">正在加载网页…</Text>
        </If>
        <WebView
          testID="web-preview-document"
          ref={(node) => { view = node; }}
          src={props.url}
          class="min-h-0 min-w-0 flex-1"
          accessibilityLabel={current()?.title || "网页预览"}
          incognito
          allowNavigation={loopbackHosts}
          onLoadStart={() => { loading.set(true); error.set(""); }}
          onLoad={() => { loading.set(false); if (error() === loadTimeoutMessage) error.set(""); }}
          onNavigationStateChange={(navigation) => {
            current.set(navigation);
            const url = localPreviewUrl(navigation.url);
            if (url && !editingAddress) draft.set(url);
          }}
          onError={({ code }) => {
            loading.set(false);
            if (code === "ERR_FEATURE_UNAVAILABLE_ON_PLATFORM") available.set(false);
            else error.set("无法加载网页。请检查本地服务和地址。");
          }}
        />
      </If>
    </View>
  );
}
