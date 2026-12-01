import { batch, computed, effect, signal, Text, View } from "nsh";
import type { JSX, ViewRef } from "nsh";
import { Conversation } from "yoke/native";

import { rounded, shape } from "./shadcn/theme";
import { Button } from "./shadcn/ui/button";
import { Input } from "./shadcn/ui/input";
import { Plus } from "./shadcn/ui/lib/icons";
import { ListboxEmpty } from "./shadcn/ui/lib/listbox";
import { Select, SelectContent, SelectItem, SelectTrigger } from "./shadcn/ui/select";

type ProviderSnapshot = ReturnType<typeof Conversation.providerSettings>;
type Provider = ProviderSnapshot["providers"][number];
type Editor = { kind: "create" } | { kind: "edit"; provider: Provider };
type DefaultModel = { provider: string; model: string };
type Choice = { value: string; title: string };
type ModelListing =
  | { kind: "idle" }
  | { kind: "loading" }
  | { kind: "ready"; models: string[] }
  | { kind: "failed"; message: string };

const panel = "border border-border bg-card";
const fieldLabel = "text-xs font-semibold text-foreground";
const inputOptions = { autoCapitalize: "none", autoCorrect: false } as const;
const providerValue = (name: string) => `provider:${name}`;
const modelValue = (id: string) => `model:${id}`;

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

function Field(props: { label: string; children?: JSX.Element }) {
  return (
    <View class="min-w-0 gap-1.5">
      <Text class={fieldLabel}>{props.label}</Text>
      {props.children}
    </View>
  );
}

function SettingsSelect(props: {
  testID: string;
  label: string;
  placeholder?: string;
  searchLabel?: string;
  disabled: boolean;
  value: string | null;
  choices: Choice[];
  onChange: (value: string) => void;
}) {
  return (
    <Select
      value={props.value}
      disabled={props.disabled}
      placeholder={props.placeholder}
      onChange={({ value }) => { if (value !== null) props.onChange(value); }}
    >
      <SelectTrigger testID={props.testID} accessibilityLabel={props.label} style={{ width: "100%" }} />
      <SelectContent
        cover={false}
        searchable={!!props.searchLabel}
        searchPlaceholder={props.searchLabel}
        searchAccessibilityLabel={props.searchLabel}
        empty={<ListboxEmpty label="未找到匹配项" />}
      >
        <Each of={props.choices} key={(choice) => choice.value}>
          {(choice) => <SelectItem value={choice().value}>{choice().title}</SelectItem>}
        </Each>
      </SelectContent>
    </Select>
  );
}

function defaultModel(snapshot: ProviderSnapshot): DefaultModel {
  const provider = snapshot.defaultProvider ?? "";
  const model = provider
    ? snapshot.providers.find(({ name }) => name === provider)?.model
    : snapshot.topLevelModel;
  return { provider, model: model ?? "" };
}

function DefaultModelSettings(props: {
  snapshot: ProviderSnapshot;
  disabled: boolean;
  onSave: (snapshot: ProviderSnapshot) => void;
}) {
  const saved = computed(() => defaultModel(props.snapshot));
  const draft = signal<DefaultModel | undefined>(undefined);
  const current = () => draft() ?? saved();
  const saving = signal(false);
  const failure = signal("");
  const savedNotice = signal(false);
  const disabled = () => props.disabled || saving();
  const providerChoices = computed(() => [
    { value: providerValue(""), title: "顶层配置" },
    ...props.snapshot.providers.map(({ name }) => ({ value: providerValue(name), title: name })),
  ]);
  const knownModels = computed(() => {
    const provider = current().provider;
    const profile = props.snapshot.providers.find(({ name }) => name === provider);
    const candidates = provider
      ? [profile?.model, ...(profile?.models ?? [])]
      : [props.snapshot.topLevelModel, props.snapshot.environmentModel, ...props.snapshot.topLevelModels];
    return [...new Set(candidates.flatMap((id) => id?.trim() ? [id.trim()] : []))];
  });
  const manual = signal(false);
  const modelChoices = computed(() => [
    ...knownModels().map((id) => ({ value: modelValue(id), title: id })),
    { value: "custom", title: "输入模型 ID…" },
  ]);
  const useManual = () => manual() || (!!current().model && !knownModels().includes(current().model));
  const selection = () => useManual() ? "custom" : current().model ? modelValue(current().model) : null;
  const changed = () => current().provider !== saved().provider || current().model.trim() !== saved().model;

  function update(next: DefaultModel) {
    batch(() => {
      draft.set(next);
      failure.set("");
      savedNotice.set(false);
    });
  }

  function chooseProvider(value: string) {
    const provider = value.slice("provider:".length);
    const model = provider
      ? props.snapshot.providers.find(({ name }) => name === provider)?.model
      : props.snapshot.topLevelModel;
    batch(() => {
      manual.set(false);
      update({ provider, model: model ?? "" });
    });
  }

  function chooseModel(value: string) {
    batch(() => {
      manual.set(value === "custom");
      update({ ...current(), model: value === "custom" ? "" : value.slice("model:".length) });
    });
  }

  function save() {
    const { provider, model } = current();
    if (disabled() || !changed() || !model.trim()) return;
    batch(() => {
      saving.set(true);
      failure.set("");
    });
    try {
      const updated = Conversation.saveDefaultModel(provider, model.trim());
      batch(() => {
        props.onSave(updated);
        draft.set(undefined);
        manual.set(false);
        savedNotice.set(true);
      });
    } catch (error: unknown) {
      failure.set(`无法保存默认模型。 ${errorMessage(error)}`);
    } finally {
      saving.set(false);
    }
  }

  return (
    <View class="gap-3">
      <Text testID="default-model-heading" role="header" class="text-lg font-semibold text-foreground">默认模型</Text>
      <View class={`${panel} gap-3 p-4`} style={rounded(shape.container)}>
        <Field label="Provider">
          <SettingsSelect
            testID="default-provider"
            label="默认 Provider"
            value={providerValue(current().provider)}
            choices={providerChoices()}
            disabled={disabled()}
            onChange={chooseProvider}
          />
        </Field>
        <If when={knownModels().length > 0}>
          <Field label="模型">
            <SettingsSelect
              testID="default-model"
              label="默认模型"
              placeholder="选择模型"
              disabled={disabled()}
              value={selection()}
              choices={modelChoices()}
              onChange={chooseModel}
            />
          </Field>
        </If>
        <If when={!knownModels().length || useManual()}>
          <Field label="模型 ID">
            <Input
              {...inputOptions}
              testID="default-model-id"
              accessibilityLabel="默认模型 ID"
              placeholder="输入模型 ID"
              autoFocus={manual()}
              disabled={disabled()}
              value={current().model}
              onChange={({ value }) => update({ ...current(), model: value })}
              submitBehavior="submit"
              onSubmit={save}
            />
          </Field>
        </If>
        <If when={!current().provider && props.snapshot.environmentModel}>
          <Text class="text-xs leading-5 text-muted-foreground">
            当前环境中的 OPENAI_MODEL 优先于顶层配置。
          </Text>
        </If>
        <If when={failure()}>
          <Text testID="default-model-error" role="alert" class="text-sm text-destructive">{failure()}</Text>
        </If>
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Button
            testID="save-default-model"
            size="sm"
            variant="outline"
            disabled={props.disabled || !changed() || !current().model.trim()}
            busy={saving()}
            onPress={save}
          >
            保存默认模型
          </Button>
          <If when={savedNotice()}>
            <Text testID="default-model-saved" accessibilityLiveRegion="polite" class="text-xs text-muted-foreground">默认模型已保存</Text>
          </If>
        </View>
      </View>
    </View>
  );
}

function ProviderEditor(props: {
  editor: Editor;
  disabled: boolean;
  fetchModels: Conversation["fetchProviderModels"];
  onCancel: () => void;
  onSave: (snapshot: ProviderSnapshot) => void;
}) {
  const initial = props.editor.kind === "edit" ? props.editor.provider : undefined;
  const name = signal(initial?.name ?? "");
  const baseUrl = signal(initial?.baseUrl ?? "");
  const apiKey = signal("");
  const model = signal(initial?.model ?? "");
  const models = signal(initial?.models.join("\n") ?? "");
  const listing = signal<ModelListing>({ kind: "idle" });
  const choices = computed(() => {
    const result = listing();
    return result.kind === "ready"
      ? result.models.map((id) => ({ value: id, title: id }))
      : [];
  });
  const listingError = () => {
    const result = listing();
    return result.kind === "failed" ? result.message : undefined;
  };
  const saving = signal(false);
  const failure = signal("");
  const disabled = () => props.disabled || saving();

  async function fetchModels() {
    if (disabled() || listing().kind === "loading") return;
    const pending: ModelListing = { kind: "loading" };
    listing.set(pending);
    try {
      const results = await props.fetchModels(
        baseUrl().trim(),
        apiKey().trim() || null,
        initial?.name ?? null,
      );
      if (listing() === pending) listing.set({ kind: "ready", models: results });
    } catch (error: unknown) {
      if (listing() === pending) listing.set({ kind: "failed", message: errorMessage(error) });
    }
  }

  function save(makeDefault: boolean) {
    if (disabled()) return;
    saving.set(true);
    let snapshot: ProviderSnapshot;
    try {
      snapshot = Conversation.saveProvider(
        initial?.name ?? name().trim(),
        baseUrl().trim(),
        model().trim(),
        models().split(/\r?\n/).map((id) => id.trim()).filter(Boolean),
        apiKey().trim() || null,
        initial === undefined,
        makeDefault,
      );
    } catch (error: unknown) {
      failure.set(`无法保存 Provider。 ${errorMessage(error)}`);
      return;
    } finally {
      saving.set(false);
    }
    props.onSave(snapshot);
  }

  function change(set: (value: string) => void, connection = false) {
    return ({ value }: { value: string }) => batch(() => {
      failure.set("");
      if (connection) listing.set({ kind: "idle" });
      set(value);
    });
  }

  return (
    <View testID="provider-editor" class={`${panel} gap-3 p-4`} style={rounded(shape.container)}>
      <Text role="header" class="text-sm font-semibold text-foreground">
        {initial ? `编辑 ${initial.name}` : "添加 Provider"}
      </Text>
      <Field label="Provider 别名">
        <Input
          {...inputOptions}
          testID="provider-name"
          accessibilityLabel="Provider 别名"
          autoFocus={!initial}
          readonly={!!initial}
          disabled={disabled()}
          value={name()}
          onChange={change(name.set)}
          placeholder="例如 deepseek"
        />
      </Field>
      <Field label="API 基础地址">
        <Input
          {...inputOptions}
          testID="provider-base-url"
          accessibilityLabel="API 基础地址"
          autoFocus={!!initial}
          disabled={disabled()}
          value={baseUrl()}
          onChange={change(baseUrl.set, true)}
          placeholder="https://api.example.com/v1"
        />
      </Field>
      <Field label="API 密钥">
        <Input
          {...inputOptions}
          testID="provider-api-key"
          accessibilityLabel="API 密钥"
          masked
          disabled={disabled()}
          value={apiKey()}
          onChange={change(apiKey.set, true)}
          placeholder={initial?.hasCredentials ? "已配置，留空则保留" : "输入密钥或 $环境变量名"}
        />
        <Text class="text-xs leading-5 text-muted-foreground">以 $NAME 引用环境变量。</Text>
      </Field>
      <Field label="主要模型 ID（可选）">
        <View class="flex-row items-center gap-2">
          <Input
            {...inputOptions}
            testID="provider-model"
            accessibilityLabel="主要模型 ID"
            class="min-w-0 flex-1"
            disabled={disabled()}
            value={model()}
            onChange={change(model.set)}
            placeholder="输入模型 ID"
          />
          <Button
            testID="fetch-provider-models"
            size="sm"
            variant="outline"
            disabled={disabled() || !baseUrl().trim() || (!apiKey().trim() && !initial?.hasCredentials)}
            busy={listing().kind === "loading"}
            onPress={() => { void fetchModels(); }}
          >
            获取模型
          </Button>
        </View>
        <If when={choices().length > 0}>
          <SettingsSelect
            testID="provider-fetched-model"
            label="已发现的文本模型"
            searchLabel="搜索模型"
            value={choices().some(({ value }) => value === model()) ? model() : null}
            placeholder={`从 ${choices().length} 个文本模型中选择`}
            choices={choices()}
            disabled={disabled()}
            onChange={(value) => change(model.set)({ value })}
          />
        </If>
        <If when={listing().kind === "ready" && choices().length === 0}>
          <Text accessibilityLiveRegion="polite" class="text-xs text-muted-foreground">服务未返回可用的文本模型。</Text>
        </If>
        <If when={listingError()}>
          <Text testID="provider-model-fetch-error" role="alert" class="text-xs text-destructive">{listingError()}</Text>
        </If>
      </Field>
      <Field label="其他模型 ID（可选）">
        <Input
          {...inputOptions}
          testID="provider-models"
          accessibilityLabel="其他模型 ID，每行一个"
          multiline
          style={{ height: 72 }}
          disabled={disabled()}
          value={models()}
          onChange={change(models.set)}
          placeholder="每行填写一个模型 ID"
        />
      </Field>
      <If when={failure()}>
        <Text testID="provider-save-error" role="alert" class="text-sm text-destructive">{failure()}</Text>
      </If>
      <View class="flex-row flex-wrap items-center justify-end gap-2">
        <Button testID="cancel-provider" size="sm" variant="ghost" disabled={disabled()} onPress={props.onCancel}>
          取消
        </Button>
        <Button testID="save-provider" size="sm" variant="outline" disabled={disabled()} onPress={() => save(false)}>
          保存 Provider
        </Button>
        <Button testID="save-provider-as-default" size="sm" disabled={disabled() || !model().trim()} onPress={() => save(true)}>
          保存并设为默认
        </Button>
      </View>
    </View>
  );
}

export function ProviderSettings(props: {
  disabled: boolean;
  fetchModels: Conversation["fetchProviderModels"];
  onSave: () => void;
}) {
  const snapshot = signal<ProviderSnapshot | undefined>(undefined);
  const editor = signal<Editor | undefined>(undefined);
  const failure = signal("");
  let addProviderButton: ViewRef | undefined;
  let returnFocus: (() => void) | undefined;

  function load() {
    try {
      const settings = Conversation.providerSettings();
      batch(() => {
        snapshot.set(settings);
        failure.set("");
      });
    } catch (error: unknown) {
      failure.set(`无法读取 Provider 和模型设置。 ${errorMessage(error)}`);
    }
  }

  function openEditor(next: Editor, focus: () => void) {
    if (props.disabled || editor()) return;
    returnFocus = focus;
    editor.set(next);
  }

  function closeEditor() {
    editor.set(undefined);
  }

  function apply(next: ProviderSnapshot) {
    snapshot.set(next);
    props.onSave();
  }

  load();
  effect(() => {
    if (!editor() && returnFocus) {
      returnFocus();
      returnFocus = undefined;
    }
  });

  return (
    <View class="gap-7">
      <If when={snapshot()} else={
        <View class="items-start gap-2">
          <Text role="alert" class="text-sm text-destructive">{failure()}</Text>
          <Button size="sm" variant="outline" disabled={props.disabled} onPress={load}>重新读取设置</Button>
        </View>
      }>
        {(settings) => (
          <View class="gap-7">
            <DefaultModelSettings snapshot={settings()} disabled={props.disabled} onSave={apply} />
            <View class="gap-3">
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <Text testID="provider-settings-heading" role="header" class="text-lg font-semibold text-foreground">模型服务</Text>
                <Button
                  ref={addProviderButton}
                  testID="add-provider"
                  variant="outline"
                  size="sm"
                  icon={Plus}
                  disabled={props.disabled || !!editor()}
                  onPress={() => openEditor({ kind: "create" }, () => addProviderButton?.focus())}
                >
                  添加 Provider
                </Button>
              </View>
              <If when={editor()}>
                {(editing) => (
                  <ProviderEditor
                    editor={editing()}
                    disabled={props.disabled}
                    fetchModels={props.fetchModels}
                    onCancel={closeEditor}
                    onSave={(next) => batch(() => {
                      apply(next);
                      closeEditor();
                    })}
                  />
                )}
              </If>
              <View class={panel} style={rounded(shape.container)}>
                <If when={settings().providers.length > 0} else={
                  <Text class="px-4 py-3.5 text-sm text-muted-foreground">添加 Provider 后，可以为其配置地址、密钥和模型。</Text>
                }>
                  <Each of={settings().providers} key={(provider) => provider.name}>
                    {(provider, index) => {
                      let editButton: ViewRef | undefined;
                      return (
                        <View class={`min-w-0 flex-row items-center gap-3 px-4 py-3.5 ${index() ? "border-t border-border" : ""}`}>
                          <View class="min-w-0 flex-1 gap-1">
                            <Text class="truncate text-sm font-semibold text-foreground" tooltip={provider().name}>{provider().name}</Text>
                            <Text class="truncate text-xs text-muted-foreground" tooltip={provider().baseUrl}>{provider().baseUrl}</Text>
                          </View>
                          <Button
                            ref={editButton}
                            testID={`edit-provider-${provider().name}`}
                            accessibilityLabel={`编辑 Provider ${provider().name}`}
                            variant="ghost"
                            size="sm"
                            disabled={props.disabled || !!editor()}
                            onPress={() => openEditor({ kind: "edit", provider: provider() }, () => editButton?.focus())}
                          >
                            编辑
                          </Button>
                        </View>
                      );
                    }}
                  </Each>
                </If>
              </View>
            </View>
          </View>
        )}
      </If>
    </View>
  );
}
