import { batch, computed, effect, signal, Text, View } from "nsh";
import type { JSX, ViewRef } from "nsh";
import { Conversation } from "yoke/native";

import { colors } from "./shadcn/theme";
import { Button, IconButton } from "./shadcn/ui/button";
import { Card } from "./shadcn/ui/card";
import { Field, FieldDescription, FieldLabel } from "./shadcn/ui/field";
import { Input } from "./shadcn/ui/input";
import { ChevronDown, ChevronRight, Plus, X } from "./shadcn/ui/lib/icons";
import { ListboxEmpty } from "./shadcn/ui/lib/listbox";
import { Select, SelectContent, SelectItem, SelectTrigger } from "./shadcn/ui/select";
import { desktopColors } from "./theme";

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

const providerValue = (name: string) => `provider:${name}`;
const modelValue = (id: string) => `model:${id}`;

const inputOptions = { autoCapitalize: "none", autoCorrect: false } as const;

function errorMessage(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

function SettingField(props: { label: string; class?: string; children?: JSX.Element }) {
  return (
    <Field class={`min-w-0 ${props.class ?? ""}`}>
      <FieldLabel>{props.label}</FieldLabel>
      {props.children}
    </Field>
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
        searchClass="text-sm"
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
  compact: boolean;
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
    { value: providerValue(""), title: "全局配置" },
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
    { value: "custom", title: "手动输入…" },
  ]);
  const useManual = () => manual() || (!!current().model && !knownModels().includes(current().model));
  const selection = () => useManual() ? "custom" : current().model ? modelValue(current().model) : null;
  const changed = () => current().provider !== saved().provider || current().model.trim() !== saved().model;
  const sideBySide = () => !props.compact && knownModels().length > 0;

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
    <View class="w-full gap-4">
      <View class="flex-row items-center justify-between gap-2">
        <Text testID="default-model-heading" role="header" class="text-lg font-semibold text-foreground">默认模型</Text>
        <View class="flex-row items-center gap-2">
          <If when={savedNotice()}>
            <Text testID="default-model-saved" accessibilityLiveRegion="polite" class="text-sm text-muted-foreground">已保存</Text>
          </If>
          <Button
            testID="save-default-model"
            size="default"
            variant={changed() ? "default" : "ghost"}
            disabled={props.disabled || !changed() || !current().model.trim()}
            busy={saving()}
            onPress={save}
          >
            保存默认模型
          </Button>
        </View>
      </View>
      <Card class="px-4" style={{ gap: 16, borderColor: desktopColors.rule, boxShadow: "none" }}>
        <View class={`gap-4 ${sideBySide() ? "flex-row" : "flex-col"}`}>
          <SettingField label="提供商" class={sideBySide() ? "flex-1" : undefined}>
            <SettingsSelect
              testID="default-provider"
              label="默认提供商"
              value={providerValue(current().provider)}
              choices={providerChoices()}
              disabled={disabled()}
              onChange={chooseProvider}
            />
          </SettingField>
          <If when={knownModels().length > 0}>
            <SettingField label="模型" class={sideBySide() ? "flex-1" : undefined}>
              <SettingsSelect
                testID="default-model"
                label="默认模型"
                placeholder="选择模型"
                searchLabel="搜索模型"
                disabled={disabled()}
                value={selection()}
                choices={modelChoices()}
                onChange={chooseModel}
              />
            </SettingField>
          </If>
        </View>
        <If when={!knownModels().length || useManual()}>
          <SettingField label="模型 ID">
            <Input
              {...inputOptions}
              testID="default-model-id"
              accessibilityLabel="默认模型 ID"
              placeholder="例如 deepseek-v4.1-flash"
              autoFocus={manual()}
              disabled={disabled()}
              value={current().model}
              onChange={({ value }) => update({ ...current(), model: value })}
              submitBehavior="submit"
              onSubmit={save}
            />
          </SettingField>
        </If>
        <If when={!current().provider}>
          <Text class="text-sm leading-5 text-muted-foreground">
            全局配置从环境变量 OPENAI_* 和 config.toml 读取模型、服务地址和 API 密钥。环境变量优先。
          </Text>
        </If>
        <If when={failure()}>
          <Text testID="default-model-error" role="alert" class="text-sm text-destructive">{failure()}</Text>
        </If>
      </Card>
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
  const models = signal([...new Set([initial?.model ?? "", ...(initial?.models ?? [])].filter(Boolean))]);
  const manual = signal(false);
  const modelId = signal("");
  const listing = signal<ModelListing>({ kind: "idle" });
  const choices = computed(() => {
    const result = listing();
    return result.kind === "ready"
      ? result.models.filter((id) => !models().includes(id)).map((id) => ({ value: id, title: id }))
      : [];
  });
  const listingError = () => {
    const result = listing();
    return result.kind === "failed" ? result.message : undefined;
  };
  const saving = signal(false);
  const failure = signal("");
  const disabled = () => props.disabled || saving();
  const canSave = () => !disabled() && !!name().trim() && !!baseUrl().trim();

  function addModel(value: string) {
    const id = value.trim();
    if (!id || models().includes(id) || disabled()) return;
    batch(() => {
      models.update((items) => [...items, id]);
      if (!model()) model.set(id);
      modelId.set("");
      manual.set(false);
      failure.set("");
    });
  }

  function removeModel(id: string) {
    const remaining = models().filter((item) => item !== id);
    batch(() => {
      models.set(remaining);
      if (model() === id) model.set(remaining[0] ?? "");
      failure.set("");
    });
  }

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
    if (!canSave() || (makeDefault && !model())) return;
    saving.set(true);
    let snapshot: ProviderSnapshot;
    try {
      snapshot = Conversation.saveProvider(
        initial?.name ?? name().trim(),
        baseUrl().trim(),
        model().trim(),
        models(),
        apiKey().trim() || null,
        initial === undefined,
        makeDefault,
      );
    } catch (error: unknown) {
      failure.set(`无法保存提供商。 ${errorMessage(error)}`);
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
    <View testID="provider-editor" class="gap-4 border-t p-4" style={{ backgroundColor: desktopColors.workspace, borderColor: desktopColors.rule }}>
      <If when={!initial}>
        <SettingField label="提供商名称">
          <Input
            {...inputOptions}
            testID="provider-name"
            accessibilityLabel="提供商名称"
            autoFocus
            disabled={disabled()}
            value={name()}
            onChange={change(name.set)}
            placeholder="例如 deepseek"
          />
        </SettingField>
      </If>
      <SettingField label="API 地址">
        <Input
          {...inputOptions}
          testID="provider-base-url"
          accessibilityLabel="API 地址"
          autoFocus={!!initial}
          disabled={disabled()}
          value={baseUrl()}
          onChange={change(baseUrl.set, true)}
          placeholder="https://api.example.com/v1"
        />
      </SettingField>
      <SettingField label="API 密钥">
        <Input
          {...inputOptions}
          testID="provider-api-key"
          accessibilityLabel="API 密钥"
          masked
          disabled={disabled()}
          value={apiKey()}
          onChange={change(apiKey.set, true)}
          placeholder={initial?.hasCredentials ? "已配置，留空保留现有密钥" : "输入 API 密钥"}
        />
        <FieldDescription>也可以填 $变量名，从环境变量读取密钥。</FieldDescription>
      </SettingField>
      <View class="gap-2 border-t pt-4" style={{ borderColor: colors.line }}>
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Text role="header" class="text-base font-semibold text-foreground">可用模型</Text>
          <View class="flex-row gap-1">
            <Button
              testID="fetch-provider-models"
              size="lg"
              variant="outline"
              disabled={disabled() || !baseUrl().trim() || (!apiKey().trim() && !initial?.hasCredentials)}
              busy={listing().kind === "loading"}
              onPress={() => { void fetchModels(); }}
            >
              获取模型列表
            </Button>
            <Button testID="manual-provider-model" variant="ghost" size="lg" icon={Plus} disabled={disabled()} onPress={() => manual.update((open) => !open)}>
              {manual() ? "取消手动添加" : "手动添加"}
            </Button>
          </View>
        </View>
        <If when={models().length > 0} else={
          <Text class="text-sm text-muted-foreground">获取模型列表后选择要添加的模型。</Text>
        }>
          <Each of={models()} key={(id) => id}>
            {(id) => (
              <View class="min-w-0 flex-row items-center gap-2 border-b py-1" style={{ borderColor: colors.line }}>
                <Text class="min-w-0 flex-1 truncate text-sm text-foreground" tooltip={id()}>{id()}</Text>
                <If when={model() === id()} else={
                  <Button variant="ghost" size="lg" disabled={disabled()} onPress={() => model.set(id())}>
                    设为默认
                  </Button>
                }>
                  <Text class="text-sm text-muted-foreground" tooltip="此提供商的默认模型">默认</Text>
                </If>
                <IconButton icon={X} size="sm" disabled={disabled()} accessibilityLabel={`移除模型 ${id()}`} onPress={() => removeModel(id())} />
              </View>
            )}
          </Each>
        </If>
        <If when={choices().length > 0}>
          <SettingsSelect
            testID="provider-fetched-model"
            label="添加模型"
            searchLabel="搜索模型"
            value={null}
            placeholder="选择要添加的模型"
            choices={choices()}
            disabled={disabled()}
            onChange={addModel}
          />
        </If>
        <If when={listing().kind === "ready" && choices().length === 0}>
          <Text accessibilityLiveRegion="polite" class="text-sm text-muted-foreground">
            {models().length ? "没有可添加的新模型。" : "提供商未返回可用模型，可以手动添加。"}
          </Text>
        </If>
        <If when={listingError()}>
          <Text testID="provider-model-fetch-error" role="alert" class="text-sm text-destructive">{listingError()}</Text>
        </If>
        <If when={manual()}>
          <SettingField label="模型 ID">
            <View class="flex-row items-center gap-2">
              <Input
                {...inputOptions}
                testID="provider-model"
                accessibilityLabel="模型 ID"
                class="min-w-0 flex-1"
                autoFocus
                disabled={disabled()}
                value={modelId()}
                placeholder="例如 deepseek-v4.1-flash"
                onChange={change(modelId.set)}
                submitBehavior="submit"
                onSubmit={() => addModel(modelId())}
              />
              <Button size="lg" variant="outline" disabled={disabled() || !modelId().trim() || models().includes(modelId().trim())} onPress={() => addModel(modelId())}>
                添加
              </Button>
            </View>
          </SettingField>
        </If>
      </View>
      <If when={failure()}>
        <Text testID="provider-save-error" role="alert" class="text-sm text-destructive">{failure()}</Text>
      </If>
      <View class="flex-row flex-wrap items-center justify-end gap-2">
        <Button testID="cancel-provider" size="lg" variant="ghost" disabled={disabled()} onPress={props.onCancel}>
          取消
        </Button>
        <Button testID="save-provider" size="lg" variant="outline" disabled={!canSave()} onPress={() => save(false)}>
          保存
        </Button>
        <Button testID="save-provider-as-default" size="lg" disabled={!canSave() || !model()} onPress={() => save(true)}>
          保存并设为默认
        </Button>
      </View>
    </View>
  );
}

export function ProviderSettings(props: {
  compact: boolean;
  disabled: boolean;
  fetchModels: Conversation["fetchProviderModels"];
  onSave: () => void;
}) {
  const snapshot = signal<ProviderSnapshot | undefined>(undefined);
  const editor = signal<Editor | undefined>(undefined);
  const failure = signal("");
  const refreshed = signal(false);
  let addProviderButton: ViewRef | undefined;
  let returnFocus: (() => void) | undefined;

  function load(reload = false) {
    try {
      const settings = Conversation.providerSettings();
      batch(() => {
        snapshot.set(settings);
        failure.set("");
        refreshed.set(reload);
      });
      if (reload) props.onSave();
    } catch (error: unknown) {
      refreshed.set(false);
      failure.set(`无法读取模型设置。 ${errorMessage(error)}`);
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
    refreshed.set(false);
    failure.set("");
    props.onSave();
  }

  function renderEditor(editing: Editor) {
    return (
      <ProviderEditor
        editor={editing}
        disabled={props.disabled}
        fetchModels={props.fetchModels}
        onCancel={closeEditor}
        onSave={(next) => batch(() => {
          apply(next);
          closeEditor();
        })}
      />
    );
  }

  load();
  effect(() => {
    if (!editor() && returnFocus) {
      returnFocus();
      returnFocus = undefined;
    }
  });

  return (
    <View class="w-full gap-7">
      <If when={snapshot()} else={
        <View class="items-start gap-2">
          <Text role="alert" class="text-sm text-destructive">{failure()}</Text>
          <Button size="lg" variant="outline" disabled={props.disabled} onPress={() => load(true)}>重新读取设置</Button>
        </View>
      }>
        {(settings) => (
          <View class="w-full gap-7">
            <DefaultModelSettings snapshot={settings()} compact={props.compact} disabled={props.disabled} onSave={apply} />
            <View class="w-full gap-3">
              <View class="flex-row flex-wrap items-center justify-between gap-2">
                <Text testID="provider-settings-heading" role="header" class="text-lg font-semibold text-foreground">模型提供商</Text>
                <View class="flex-row items-center gap-2">
                  <Button testID="reload-provider-settings" variant="ghost" size="default"
                    tooltip="重新读取本地模型配置" disabled={props.disabled || !!editor()} onPress={() => load(true)}>
                    重新读取
                  </Button>
                  <Button
                    ref={addProviderButton}
                    testID="add-provider"
                    variant="outline"
                    size="default"
                    icon={Plus}
                    disabled={props.disabled || !!editor()}
                    onPress={() => openEditor({ kind: "create" }, () => addProviderButton?.focus())}
                  >
                    添加提供商
                  </Button>
                </View>
              </View>
              <If when={failure()}><Text role="alert" class="text-sm text-destructive">{failure()}</Text></If>
              <If when={refreshed()}><Text accessibilityLiveRegion="polite" class="text-sm text-muted-foreground">已读取本地配置。</Text></If>
              <Card style={{ paddingVertical: 0, gap: 0, borderColor: desktopColors.rule, boxShadow: "none" }}>
                <If when={!settings().providers.length && !editor()}>
                  <Text class="px-4 py-3.5 text-sm text-muted-foreground">还没有添加模型提供商。</Text>
                </If>
                <Each of={settings().providers} key={(provider) => provider.name}>
                  {(provider, index) => {
                    let editButton: ViewRef | undefined;
                    const editing = () => {
                      const current = editor();
                      return current?.kind === "edit" && current.provider.name === provider().name ? current : undefined;
                    };
                    const count = () => new Set([provider().model, ...provider().models].filter(Boolean)).size;
                    return (
                      <View class={index() ? "min-w-0 border-t" : "min-w-0"} style={{ borderColor: colors.line }}>
                        <View class="min-w-0 flex-row items-center gap-3 px-4 py-3.5">
                          <View class="min-w-0 flex-1 gap-1">
                            <View class="min-w-0 flex-row items-center gap-2">
                              <Text class="min-w-0 shrink truncate text-base font-medium text-foreground" tooltip={provider().name}>{provider().name}</Text>
                              <If when={settings().defaultProvider === provider().name}>
                                <Text class="shrink-0 text-sm text-muted-foreground">默认</Text>
                              </If>
                            </View>
                            <Text class="truncate text-sm text-muted-foreground" tooltip={provider().baseUrl}>{provider().baseUrl}</Text>
                          </View>
                          <Text class="shrink-0 text-sm text-muted-foreground">{count()} 个模型</Text>
                          <Button
                            ref={editButton}
                            testID={`edit-provider-${provider().name}`}
                            accessibilityLabel={`${editing() ? "收起" : "编辑"}提供商 ${provider().name}`}
                            variant="ghost"
                            size="lg"
                            icon={editing() ? ChevronDown : ChevronRight}
                            disabled={props.disabled || (!!editor() && !editing())}
                            style={editing() ? { backgroundColor: colors.muted } : undefined}
                            onPress={() => {
                              if (editing()) closeEditor();
                              else openEditor({ kind: "edit", provider: provider() }, () => editButton?.focus());
                            }}
                          >
                            {editing() ? "收起" : "编辑"}
                          </Button>
                        </View>
                        <If when={editing()}>{(current) => renderEditor(current())}</If>
                      </View>
                    );
                  }}
                </Each>
                <If when={editor()?.kind === "create"}>
                  {renderEditor({ kind: "create" })}
                </If>
              </Card>
            </View>
          </View>
        )}
      </If>
    </View>
  );
}
