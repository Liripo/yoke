import { batch, computed, effect, List, reduceMotion, signal, Text, View } from "nsh";
import type { JSX, ViewRef } from "nsh";
import { Conversation } from "yoke/native";

import { providerModelCatalog } from "./provider-model-catalog";
import { providerPresets, type ProviderApi } from "./provider-presets";
import { colors } from "./shadcn/theme";
import { Button, IconButton } from "./shadcn/ui/button";
import { Card } from "./shadcn/ui/card";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogTitle } from "./shadcn/ui/dialog";
import { Field, FieldDescription, FieldLabel } from "./shadcn/ui/field";
import { Input } from "./shadcn/ui/input";
import { ArrowLeft, ChevronRight, Icon, X } from "./shadcn/ui/lib/icons";
import { ListboxEmpty } from "./shadcn/ui/lib/listbox";
import { Select, SelectContent, SelectTrigger } from "./shadcn/ui/select";
import { desktopColors } from "./theme";

type ProviderSnapshot = ReturnType<typeof Conversation.providerSettings>;
type Provider = ProviderSnapshot["providers"][number];
type Preset = (typeof providerPresets)[number];
type Editor = { kind: "create"; preset: Preset | null } | { kind: "edit"; provider: Provider };
type Choice = { value: string; title: string };
type DefaultChoice = Choice & { provider: string; model: string };
const apiChoices: { value: ProviderApi; title: string }[] = [
  { value: "openai-responses", title: "OpenAI Responses" },
  { value: "openai-completions", title: "OpenAI Chat Completions" },
  { value: "anthropic-messages", title: "Anthropic Messages" },
  { value: "google-generative-ai", title: "Gemini API" },
];
type ModelListing =
  | { kind: "idle" }
  | { kind: "loading" }
  | { kind: "ready"; count: number }
  | { kind: "failed"; message: string };

function providerTitle(name: string) {
  return providerPresets.find((preset) => preset.name === name.toLowerCase())?.title ?? name;
}

function endpointOrigin(address: string) {
  try {
    return new URL(address.trim()).origin;
  } catch {
    return undefined;
  }
}

function modelIds(primary: string | null | undefined, models: string[]) {
  return [...new Set(primary ? [primary, ...models] : models)];
}

function defaultChoice(provider: string, model: string, source: string): DefaultChoice {
  return { provider, model, value: JSON.stringify([provider, model]), title: `${model} · ${source}` };
}

function currentDefault(snapshot: ProviderSnapshot) {
  const { defaultProvider, providers, topLevelModel, environmentModel } = snapshot;
  const model = defaultProvider
    ? providers.find(({ name }) => name === defaultProvider)?.model
    : environmentModel?.trim() ?? topLevelModel;
  return model ? JSON.stringify([defaultProvider ?? "", model]) : null;
}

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
  triggerRef?: (node: ViewRef) => void;
  onChange: (value: string) => void;
}) {
  return (
    <Select
      value={props.value}
      disabled={props.disabled}
      placeholder={props.placeholder}
      onChange={({ value }) => { if (value !== null) props.onChange(value); }}
    >
      <SelectTrigger ref={(node) => props.triggerRef?.(node)}
        testID={props.testID} accessibilityLabel={props.label}
        displayTitle={props.choices.find(({ value }) => value === props.value)?.title}
        style={{ width: "100%" }} />
      <SelectContent
        items={props.choices}
        cover={false}
        searchable={!!props.searchLabel}
        searchPlaceholder={props.searchLabel}
        searchAccessibilityLabel={props.searchLabel}
        searchClass="text-sm"
        empty={<ListboxEmpty label="未找到匹配项" />}
      />
    </Select>
  );
}

function DefaultModelSettings(props: {
  snapshot: ProviderSnapshot;
  disabled: boolean;
  onSave: (snapshot: ProviderSnapshot) => void;
}) {
  const failure = signal("");
  const environmentModel = () => props.snapshot.environmentModel?.trim();
  const choices = computed(() => {
    const { providers, topLevelModel, topLevelModels } = props.snapshot;
    const environment = environmentModel();
    const fallback = environment === undefined
      ? modelIds(topLevelModel, topLevelModels).map((id) => defaultChoice("", id, "配置文件"))
      : environment ? [defaultChoice("", environment, "环境变量")] : [];
    return [
      ...providers.flatMap(({ name, model, models }) =>
        modelIds(model, models).map((id) => defaultChoice(name, id, providerTitle(name))),
      ),
      ...fallback,
    ];
  });
  const current = () => currentDefault(props.snapshot);

  function select(value: string) {
    const choice = choices().find((option) => option.value === value);
    if (!choice || props.disabled || value === current()) return;
    failure.set("");
    try {
      props.onSave(Conversation.saveDefaultModel(choice.provider, choice.model));
    } catch (error: unknown) {
      failure.set(`无法保存默认模型。 ${errorMessage(error)}`);
    }
  }

  return (
    <Card class="px-4" style={{ gap: 12, borderColor: desktopColors.rule, boxShadow: "none" }}>
      <SettingField label="会话默认模型">
        <SettingsSelect
          testID="default-model"
          label="会话默认模型"
          placeholder={choices().length ? "选择模型" : "配置服务商后可选择"}
          searchLabel="搜索模型或提供商"
          disabled={props.disabled || choices().length === 0}
          value={current()}
          choices={choices()}
          onChange={select}
        />
        <FieldDescription>用于未单独选择模型的会话。</FieldDescription>
        <If when={failure()}>
          <Text testID="default-model-error" role="alert" class="text-sm text-destructive">{failure()}</Text>
        </If>
      </SettingField>
    </Card>
  );
}

function ProviderEditor(props: {
  editor: Editor;
  makeDefault: boolean;
  disabled: boolean;
  fetchModels: Conversation["fetchProviderModels"];
  onCancel: () => void;
  onSave: (snapshot: ProviderSnapshot) => void;
}) {
  const initial = props.editor.kind === "edit" ? props.editor.provider : undefined;
  const preset = props.editor.kind === "create" ? props.editor.preset
    : providerPresets.find(({ name }) => name === initial?.name.toLowerCase());
  const name = signal(initial?.name ?? preset?.name ?? "");
  const baseUrl = signal(initial?.baseUrl ?? preset?.baseUrl ?? "");
  const api = signal(apiChoices.find(({ value }) => value === initial?.api)?.value ?? preset?.api ?? "openai-responses");
  const apiKey = signal("");
  const preferredModel = signal(initial?.model ?? "");
  const savedModels = signal(modelIds(initial?.model, initial?.models ?? []));
  const fetchedModels = signal<string[]>([]);
  const excludedModels = signal(new Set<string>());
  const managing = signal(false);
  const modelQuery = signal("");
  const listing = signal<ModelListing>({ kind: "idle" });
  const catalog = computed(() =>
    preset?.baseUrl && !initial?.model && !(initial?.models.length)
    && api() === preset.api && baseUrl().trim().replace(/\/+$/, "") === preset.baseUrl
      ? providerModelCatalog[preset.name] ?? []
      : [],
  );
  const models = computed(() => {
    const discovered = fetchedModels().length ? fetchedModels() : catalog();
    return modelIds(undefined, [...savedModels(), ...discovered]).filter((id) => !excludedModels().has(id));
  });
  const choices = computed(() => models().map((id) => ({ value: id, title: id })));
  const primaryModel = computed(() => models().includes(preferredModel()) ? preferredModel() : models()[0] ?? "");
  const modelFilter = computed(() => {
    const query = modelQuery().trim().toLowerCase();
    return models().filter((id) => id.toLowerCase().includes(query));
  });
  const listingCount = () => {
    const state = listing();
    return state.kind === "ready" ? state.count : undefined;
  };
  const listingError = () => {
    const state = listing();
    return state.kind === "failed" ? state.message : undefined;
  };
  const saving = signal(false);
  const failure = signal("");
  const disabled = () => props.disabled || saving();
  const needsNewKey = () => !!initial?.hasCredentials
    && endpointOrigin(initial.baseUrl) !== endpointOrigin(baseUrl());
  const hasKey = () => !!apiKey().trim() || (!!initial?.hasCredentials && !needsNewKey());
  const canFetch = () => !disabled() && !!baseUrl().trim()
    && hasKey();
  const canSave = () => !disabled() && listing().kind !== "loading" && !!name().trim() && !!baseUrl().trim()
    && (!needsNewKey() || !!apiKey().trim());
  const saveAsDefault = () => props.makeDefault && !!primaryModel() && hasKey();
  const heading = initial ? providerTitle(initial.name) : preset?.title ?? "自定义服务商";

  function addModel() {
    const id = modelQuery().trim();
    if (!id || models().includes(id) || disabled()) return;
    batch(() => {
      preferredModel.set(primaryModel() || id);
      savedModels.update((items) => modelIds(id, items));
      excludedModels.update((items) => {
        const next = new Set(items);
        next.delete(id);
        return next;
      });
      modelQuery.set("");
      failure.set("");
    });
  }

  function removeModel(id: string) {
    batch(() => {
      if (primaryModel() === id) preferredModel.set(models().find((item) => item !== id) ?? "");
      excludedModels.update((items) => new Set([...items, id]));
      failure.set("");
    });
  }

  async function fetchModels() {
    if (!canFetch() || listing().kind === "loading") return;
    const pending: ModelListing = { kind: "loading" };
    listing.set(pending);
    try {
      const results = await props.fetchModels(
        baseUrl().trim(),
        apiKey().trim() || null,
        initial?.name ?? null,
        api(),
      );
      if (listing() === pending) batch(() => {
        fetchedModels.set(results);
        listing.set({ kind: "ready", count: results.length });
      });
    } catch (error: unknown) {
      if (listing() === pending) listing.set({ kind: "failed", message: errorMessage(error) });
    }
  }

  function save() {
    if (!canSave()) return;
    saving.set(true);
    let snapshot: ProviderSnapshot;
    try {
      snapshot = Conversation.saveProvider(
        initial?.name ?? name().trim(),
        baseUrl().trim(),
        primaryModel(),
        models(),
        apiKey().trim() || null,
        initial === undefined,
        saveAsDefault(),
        api(),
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
      if (connection) resetListing();
      set(value);
    });
  }

  function resetListing() {
    listing.set({ kind: "idle" });
    fetchedModels.set([]);
  }

  function changeApi(value: string) {
    const choice = apiChoices.find((option) => option.value === value);
    if (choice && choice.value !== api()) batch(() => {
      failure.set("");
      resetListing();
      api.set(choice.value);
    });
  }

  return (
    <View testID="provider-editor" class="w-full gap-5">
      <View class="flex-row items-center gap-2">
        <IconButton testID="back-to-providers" icon={ArrowLeft} size="default"
          accessibilityLabel="返回服务商列表" tooltip="返回服务商列表" onPress={props.onCancel} />
        <Text role="header" class="min-w-0 flex-1 truncate text-lg font-semibold text-foreground">{heading}</Text>
      </View>
      <Card class="gap-4 px-4" style={{ borderColor: desktopColors.rule, boxShadow: "none" }}>
        <If when={!initial && !preset}>
          <SettingField label="服务商名称">
            <Input
              {...inputOptions}
              testID="provider-name"
              accessibilityLabel="服务商名称"
              autoFocus
              disabled={disabled()}
              value={name()}
              onChange={change(name.set)}
            />
          </SettingField>
        </If>
        <SettingField label="API 密钥">
          <Input
            {...inputOptions}
            testID="provider-api-key"
            accessibilityLabel="API 密钥"
            autoFocus={!!initial || !!preset}
            masked
            disabled={disabled()}
            value={apiKey()}
            onChange={change(apiKey.set, true)}
            placeholder={initial?.hasCredentials && !needsNewKey() ? "已配置，留空保留" : "输入 API 密钥"}
          />
          <If when={needsNewKey()} else={<FieldDescription>也可引用 {preset?.keyEnv ? `$${preset.keyEnv}` : "$变量名"}。</FieldDescription>}>
            <FieldDescription>Base URL 的来源已更改，请填写对应的密钥。</FieldDescription>
          </If>
        </SettingField>
        <SettingField label="Base URL">
          <Input
            {...inputOptions}
            testID="provider-base-url"
            accessibilityLabel="Base URL"
            disabled={disabled()}
            value={baseUrl()}
            onChange={change(baseUrl.set, true)}
            placeholder={preset?.baseUrlPlaceholder ?? "https://api.example.com/v1"}
          />
          <If when={preset?.help}><FieldDescription>{preset?.help}</FieldDescription></If>
        </SettingField>
        <SettingField label="API 协议">
          <SettingsSelect testID="provider-api" label="API 协议" value={api()}
            choices={apiChoices} disabled={disabled()} onChange={changeApi} />
        </SettingField>
      </Card>
      <View class="gap-2.5">
        <View class="flex-row flex-wrap items-center justify-between gap-2">
          <Text role="header" class="text-base font-semibold text-foreground">模型</Text>
          <View class="flex-row items-center gap-1">
            <Button testID="manual-provider-model" variant="ghost" size="default"
              expanded={managing()} disabled={disabled()} onPress={() => managing.update((open) => !open)}>
              {managing() ? "收起管理" : "管理模型"}
            </Button>
            <Button testID="fetch-provider-models" variant="outline" size="default"
              disabled={!canFetch()} busy={listing().kind === "loading"}
              onPress={() => { void fetchModels(); }}>
              获取模型
            </Button>
          </View>
        </View>
        <SettingField label="首选模型">
          <SettingsSelect
            testID="provider-fetched-model"
            label="首选模型"
            searchLabel="搜索模型"
            value={primaryModel() || null}
            placeholder="获取模型或输入模型 ID"
            choices={choices()}
            disabled={disabled() || choices().length === 0}
            onChange={preferredModel.set}
          />
        </SettingField>
        <If when={listingCount() !== undefined}>
          <Text testID="provider-model-fetch-success" accessibilityLiveRegion="polite" class="text-sm text-muted-foreground">
            {listingCount() ? `已获取 ${listingCount()} 个模型` : "服务商未返回可用模型。"}
          </Text>
        </If>
        <If when={listingError()}>
          <Text testID="provider-model-fetch-error" role="alert" class="text-sm text-destructive">{listingError()}</Text>
        </If>
        <If when={managing()}>
          <Card class="gap-2 px-3" style={{ borderColor: desktopColors.rule, boxShadow: "none" }}>
            <SettingField label="模型 ID">
              <View class="flex-row items-center gap-2">
                <Input
                  {...inputOptions}
                  testID="provider-model"
                  accessibilityLabel="模型 ID"
                  class="min-w-0 flex-1"
                  autoFocus
                  disabled={disabled()}
                  value={modelQuery()}
                  placeholder="搜索或输入模型 ID"
                  onChange={({ value }) => modelQuery.set(value)}
                />
                <Button size="default" variant="outline"
                  disabled={disabled() || !modelQuery().trim() || models().includes(modelQuery().trim())}
                  onPress={addModel}>
                  添加
                </Button>
              </View>
            </SettingField>
            <If when={modelFilter().length > 0}>
              <List each={modelFilter()} keyExtractor={(id) => id} estimatedItemSize={36}
                style={{ height: Math.min(modelFilter().length * 36, 160) }}>
                {(id) => (
                  <View class="h-9 min-w-0 flex-row items-center gap-2 border-t" style={{ borderColor: colors.line }}>
                    <Text class="min-w-0 flex-1 truncate text-sm text-foreground" tooltip={id()}>{id()}</Text>
                    <IconButton icon={X} size="sm" disabled={disabled()}
                      accessibilityLabel={`移除模型 ${id()}`} tooltip={`移除 ${id()}`} onPress={() => removeModel(id())} />
                  </View>
                )}
              </List>
            </If>
          </Card>
        </If>
      </View>
      <If when={failure()}>
        <Text testID="provider-save-error" role="alert" class="text-sm text-destructive">{failure()}</Text>
      </If>
      <View class="flex-row items-center justify-end gap-2">
        <Button testID="cancel-provider" size="lg" variant="ghost" disabled={disabled()} onPress={props.onCancel}>
          取消
        </Button>
        <Button testID="save-provider" size="lg" disabled={!canSave()} onPress={save}>
          {saveAsDefault() ? "保存并设为默认" : "保存"}
        </Button>
      </View>
    </View>
  );
}

function providerStatus(provider: Provider) {
  const count = modelIds(provider.model, provider.models).length;
  return !provider.hasCredentials ? "待填写密钥" : count ? `${count} 个模型` : "待添加模型";
}

const providerRowStyle = {
  height: 46, paddingHorizontal: 14, borderWidth: 0, borderRadius: 0, boxShadow: "none",
};

export function ProviderSettings(props: {
  disabled: boolean;
  fetchModels: Conversation["fetchProviderModels"];
  onSave: () => void;
}) {
  const snapshot = signal<ProviderSnapshot | undefined>(undefined);
  const editor = signal<Editor | undefined>(undefined);
  const deleteTarget = signal<Provider | undefined>(undefined);
  const deleteDescription = () => snapshot()?.defaultProvider === deleteTarget()?.name
    ? "将移除本机保存的连接配置和模型列表，同时清除默认服务商选择。"
    : "将移除本机保存的连接配置和模型列表。";
  const availablePresets = computed(() => {
    const names = new Set(snapshot()?.providers.map(({ name }) => name.toLowerCase()));
    return providerPresets.filter(({ name }) => !names.has(name));
  });
  const failure = signal("");
  const refreshed = signal(false);
  let addProviderButton: ViewRef | undefined;
  let customProviderButton: ViewRef | undefined;
  let cancelDeleteButton: ViewRef | undefined;
  let deleteReturnFocus: ViewRef | undefined;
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

  function removeProvider() {
    const target = deleteTarget();
    if (!target || props.disabled) return;
    try {
      const next = Conversation.removeProvider(target.name);
      deleteReturnFocus = addProviderButton;
      apply(next);
    } catch (error: unknown) {
      failure.set(`无法删除服务商。 ${errorMessage(error)}`);
    }
    deleteTarget.set(undefined);
  }

  load();
  effect(() => {
    if (!editor() && returnFocus) {
      returnFocus();
      returnFocus = undefined;
    }
  });

  return (
    <View class="w-full">
      <If when={snapshot()} else={
        <View class="items-start gap-2">
          <Text role="alert" class="text-sm text-destructive">{failure()}</Text>
          <Button size="lg" variant="outline" disabled={props.disabled} onPress={() => load(true)}>重新读取设置</Button>
        </View>
      }>
        {(settings) => (
          <View class="w-full">
            <View class="w-full flex-col gap-6" style={{ display: editor() ? "none" : "flex" }} accessibilityElementsHidden={!!editor()}>
              <DefaultModelSettings snapshot={settings()} disabled={props.disabled || !!editor()} onSave={apply} />
              <View class="w-full gap-2.5">
                <View class="flex-row items-center justify-between gap-2">
                  <Text testID="provider-settings-heading" role="header" class="text-lg font-semibold text-foreground">模型服务商</Text>
                  <Button testID="reload-provider-settings" variant="ghost" size="default"
                    tooltip="重新读取本地模型配置" disabled={props.disabled} onPress={() => load(true)}>
                    重新读取
                  </Button>
                </View>
                <If when={failure()}><Text role="alert" class="text-sm text-destructive">{failure()}</Text></If>
                <If when={refreshed()}><Text accessibilityLiveRegion="polite" class="text-sm text-muted-foreground">已读取本地配置。</Text></If>
                <If when={settings().providers.length > 0}
                  else={<Text class="py-2 text-sm text-muted-foreground">尚未添加服务商</Text>}>
                  <Card class="overflow-hidden" style={{ padding: 0, gap: 0, borderColor: desktopColors.rule, boxShadow: "none" }}>
                    <Each of={settings().providers} key={(provider) => provider.name}>
                      {(provider, index) => {
                        let editButton: ViewRef | undefined;
                        let deleteButton: ViewRef | undefined;
                        const title = () => providerTitle(provider().name);
                        return (
                          <View class={`min-w-0 flex-row items-center pr-2 ${index() ? "border-t" : ""}`} style={{ borderColor: colors.line }}>
                            <Button ref={(node) => { editButton = node; }} testID={`edit-provider-${provider().name}`}
                              variant="ghost" size="default" class="min-w-0 flex-1" style={providerRowStyle}
                              accessibilityLabel={`${title()}，${providerStatus(provider())}`} disabled={props.disabled}
                              onPress={() => openEditor({ kind: "edit", provider: provider() }, () => editButton?.focus())}>
                              <View class="min-w-0 flex-1 flex-row items-center gap-3">
                                <Text class="min-w-0 flex-1 truncate text-sm font-medium text-foreground" tooltip={title()}>{title()}</Text>
                                <Text class="shrink-0 text-xs text-muted-foreground">{providerStatus(provider())}</Text>
                                <Icon icon={ChevronRight} size={14} tint={desktopColors.quiet} />
                              </View>
                            </Button>
                            <Button ref={(node) => { deleteButton = node; }} testID={`delete-provider-${provider().name}`}
                              size="sm" variant="ghost" accessibilityLabel={`删除 ${title()}`} disabled={props.disabled}
                              onPress={() => { deleteReturnFocus = deleteButton; deleteTarget.set(provider()); }}>删除</Button>
                          </View>
                        );
                      }}
                    </Each>
                  </Card>
                </If>
                <View class="w-full flex-row items-center gap-2">
                  <View class="min-w-0 flex-1">
                    <SettingsSelect testID="add-provider" label="添加服务商" placeholder="添加服务商…"
                      value={null} searchLabel="搜索服务商" disabled={props.disabled || !availablePresets().length}
                      choices={availablePresets().map(({ name, title }) => ({ value: name, title }))}
                      triggerRef={(node) => { addProviderButton = node; }}
                      onChange={(value) => {
                        const preset = availablePresets().find(({ name }) => name === value);
                        if (preset) openEditor({ kind: "create", preset }, () => addProviderButton?.focus());
                      }} />
                  </View>
                  <Button ref={(node) => { customProviderButton = node; }} testID="add-custom-provider"
                    variant="outline" size="default" disabled={props.disabled}
                    onPress={() => openEditor({ kind: "create", preset: null }, () => customProviderButton?.focus())}>
                    自定义服务商
                  </Button>
                </View>
              </View>
            </View>
            <If when={editor()}>
              {(editing) => (
                <ProviderEditor
                  editor={editing()}
                  makeDefault={!settings().defaultProvider && currentDefault(settings()) === null}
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
          </View>
        )}
      </If>
      <Dialog open={!!deleteTarget()} onOpen={() => cancelDeleteButton?.focus()} onClose={() => deleteReturnFocus?.focus()}
        onOpenChange={({ open }) => { if (!open) deleteTarget.set(undefined); }}>
        <DialogContent testID="provider-delete-dialog" role="alertdialog" accessibilityLabel="删除服务商"
          accessibilityDescription={deleteDescription()} animation={reduceMotion() ? "none" : "fade"} closeOnBackdropPress={false} width={380}>
          <DialogTitle>删除「{providerTitle(deleteTarget()?.name ?? "")}」？</DialogTitle>
          <DialogDescription>{deleteDescription()}</DialogDescription>
          <DialogFooter>
            <Button testID="cancel-delete-provider" ref={(node) => { cancelDeleteButton = node; }}
              variant="outline" onPress={() => deleteTarget.set(undefined)}>取消</Button>
            <Button testID="confirm-delete-provider" variant="destructive" disabled={props.disabled}
              onPress={removeProvider}>删除服务商</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </View>
  );
}
