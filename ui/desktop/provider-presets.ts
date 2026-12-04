export type ProviderApi =
  | "openai-responses"
  | "openai-completions"
  | "anthropic-messages"
  | "google-generative-ai";

export type ProviderPreset = {
  name: string;
  title: string;
  baseUrl: string;
  baseUrlPlaceholder?: string;
  api: ProviderApi;
  keyEnv?: string;
  help?: string;
};

export const providerPresets: readonly ProviderPreset[] = [
  { name: "deepseek", title: "DeepSeek", baseUrl: "https://api.deepseek.com", api: "openai-responses", keyEnv: "DEEPSEEK_API_KEY" },
  { name: "openai", title: "OpenAI", baseUrl: "https://api.openai.com/v1", api: "openai-responses", keyEnv: "OPENAI_API_KEY" },
  { name: "anthropic", title: "Anthropic", baseUrl: "https://api.anthropic.com", api: "anthropic-messages", keyEnv: "ANTHROPIC_API_KEY" },
  { name: "google", title: "Google Gemini", baseUrl: "https://generativelanguage.googleapis.com/v1beta", api: "google-generative-ai", keyEnv: "GEMINI_API_KEY" },
  { name: "openrouter", title: "OpenRouter", baseUrl: "https://openrouter.ai/api/v1", api: "openai-completions", keyEnv: "OPENROUTER_API_KEY" },
  {
    name: "amazon-bedrock",
    title: "Amazon Bedrock · Mantle",
    baseUrl: "",
    baseUrlPlaceholder: "https://bedrock-mantle.{region}.api.aws/v1",
    api: "openai-responses",
    keyEnv: "AWS_BEARER_TOKEN_BEDROCK",
    help: "将 {region} 换成 AWS 区域，使用 Bedrock API Key。",
  },
  { name: "ant-ling", title: "Ant Ling", baseUrl: "https://api.ant-ling.com/v1", api: "openai-completions", keyEnv: "ANT_LING_API_KEY" },
  {
    name: "azure",
    title: "Azure OpenAI",
    baseUrl: "",
    baseUrlPlaceholder: "https://{resource}.openai.azure.com/openai/v1",
    api: "openai-responses",
    keyEnv: "AZURE_OPENAI_AUTH_TOKEN",
    help: "填写 Azure 资源地址和 Microsoft Entra 访问令牌。模型 ID 填部署名称。",
  },
  { name: "baseten", title: "Baseten", baseUrl: "https://inference.baseten.co/v1", api: "openai-completions", keyEnv: "BASETEN_API_KEY" },
  { name: "cerebras", title: "Cerebras", baseUrl: "https://api.cerebras.ai/v1", api: "openai-completions", keyEnv: "CEREBRAS_API_KEY" },
  {
    name: "cloudflare-ai-gateway",
    title: "Cloudflare AI Gateway",
    baseUrl: "",
    baseUrlPlaceholder: "https://gateway.ai.cloudflare.com/v1/{account}/{gateway}/compat",
    api: "openai-completions",
    keyEnv: "CLOUDFLARE_API_KEY",
    help: "将 {account} 和 {gateway} 换成实际 ID，使用有 Workers AI 权限的 API 令牌。",
  },
  {
    name: "cloudflare-workers-ai",
    title: "Cloudflare Workers AI",
    baseUrl: "",
    baseUrlPlaceholder: "https://api.cloudflare.com/client/v4/accounts/{account}/ai/v1",
    api: "openai-completions",
    keyEnv: "CLOUDFLARE_API_KEY",
    help: "将 {account} 换成 Cloudflare 账户 ID，使用有 Workers AI 权限的 API 令牌。",
  },
  { name: "fireworks", title: "Fireworks AI", baseUrl: "https://api.fireworks.ai/inference", api: "anthropic-messages", keyEnv: "FIREWORKS_API_KEY" },
  { name: "fireworks-openai", title: "Fireworks AI · OpenAI", baseUrl: "https://api.fireworks.ai/inference/v1", api: "openai-completions", keyEnv: "FIREWORKS_API_KEY" },
  {
    name: "github-copilot",
    title: "GitHub Copilot",
    baseUrl: "https://api.individual.githubcopilot.com",
    api: "openai-responses",
    keyEnv: "GITHUB_COPILOT_API_KEY",
    help: "使用已交换的 Copilot 会话令牌，过期后需要更新。",
  },
  {
    name: "github-copilot-chat",
    title: "GitHub Copilot · Chat Completions",
    baseUrl: "https://api.individual.githubcopilot.com",
    api: "openai-completions",
    keyEnv: "GITHUB_COPILOT_API_KEY",
    help: "使用已交换的 Copilot 会话令牌，过期后需要更新。",
  },
  {
    name: "google-vertex",
    title: "Google Vertex AI",
    baseUrl: "",
    baseUrlPlaceholder: "https://aiplatform.googleapis.com/v1/projects/{project}/locations/{location}/endpoints/openapi",
    api: "openai-completions",
    help: "填写 Google Cloud 项目和区域，使用 OAuth 访问令牌。令牌过期后需要更新。",
  },
  { name: "groq", title: "Groq", baseUrl: "https://api.groq.com/openai/v1", api: "openai-completions", keyEnv: "GROQ_API_KEY" },
  { name: "huggingface", title: "Hugging Face", baseUrl: "https://router.huggingface.co/v1", api: "openai-completions", keyEnv: "HF_TOKEN" },
  { name: "kimi-coding", title: "Kimi for Coding", baseUrl: "https://api.kimi.com/coding/v1", api: "openai-completions", keyEnv: "KIMI_API_KEY" },
  { name: "meta", title: "Meta", baseUrl: "https://api.meta.ai/v1", api: "openai-responses", keyEnv: "META_API_KEY" },
  { name: "minimax", title: "MiniMax", baseUrl: "https://api.minimax.io/anthropic", api: "anthropic-messages", keyEnv: "MINIMAX_API_KEY" },
  { name: "minimax-cn", title: "MiniMax 中国", baseUrl: "https://api.minimaxi.com/anthropic", api: "anthropic-messages", keyEnv: "MINIMAX_CN_API_KEY" },
  { name: "mistral", title: "Mistral", baseUrl: "https://api.mistral.ai/v1", api: "openai-responses", keyEnv: "MISTRAL_API_KEY" },
  { name: "moonshotai", title: "Moonshot AI", baseUrl: "https://api.moonshot.ai/v1", api: "openai-completions", keyEnv: "MOONSHOT_API_KEY" },
  { name: "moonshotai-cn", title: "Moonshot AI 中国", baseUrl: "https://api.moonshot.cn/v1", api: "openai-completions", keyEnv: "MOONSHOT_API_KEY" },
  { name: "nvidia", title: "NVIDIA", baseUrl: "https://integrate.api.nvidia.com/v1", api: "openai-completions", keyEnv: "NVIDIA_API_KEY" },
  {
    name: "openai-codex",
    title: "OpenAI Codex · ChatGPT 订阅",
    baseUrl: "https://chatgpt.com/backend-api/codex",
    api: "openai-responses",
    keyEnv: "CHATGPT_ACCESS_TOKEN",
    help: "使用 ChatGPT 订阅的访问令牌。若服务要求账号 ID，设置 CHATGPT_ACCOUNT_ID。",
  },
  { name: "opencode", title: "OpenCode Zen", baseUrl: "https://opencode.ai/inference", api: "openai-completions", keyEnv: "OPENCODE_API_KEY" },
  { name: "opencode-responses", title: "OpenCode Zen · Responses", baseUrl: "https://opencode.ai/inference", api: "openai-responses", keyEnv: "OPENCODE_API_KEY" },
  { name: "opencode-anthropic", title: "OpenCode Zen · Anthropic", baseUrl: "https://opencode.ai/inference/anthropic", api: "anthropic-messages", keyEnv: "OPENCODE_API_KEY" },
  { name: "opencode-gemini", title: "OpenCode Zen · Gemini", baseUrl: "https://opencode.ai/inference/google/v1beta", api: "google-generative-ai", keyEnv: "OPENCODE_API_KEY" },
  { name: "opencode-go", title: "OpenCode Go", baseUrl: "https://opencode.ai/inference/go", api: "openai-completions", keyEnv: "OPENCODE_API_KEY" },
  { name: "opencode-go-responses", title: "OpenCode Go · Responses", baseUrl: "https://opencode.ai/inference/go", api: "openai-responses", keyEnv: "OPENCODE_API_KEY" },
  { name: "opencode-go-anthropic", title: "OpenCode Go · Anthropic", baseUrl: "https://opencode.ai/inference/go/anthropic", api: "anthropic-messages", keyEnv: "OPENCODE_API_KEY" },
  { name: "opencode-go-gemini", title: "OpenCode Go · Gemini", baseUrl: "https://opencode.ai/inference/go/google/v1beta", api: "google-generative-ai", keyEnv: "OPENCODE_API_KEY" },
  { name: "openrouter-anthropic", title: "OpenRouter · Anthropic", baseUrl: "https://openrouter.ai/api", api: "anthropic-messages", keyEnv: "OPENROUTER_API_KEY" },
  { name: "qwen-token-plan", title: "Qwen Token Plan", baseUrl: "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1", api: "openai-completions", keyEnv: "QWEN_TOKEN_PLAN_API_KEY" },
  { name: "qwen-token-plan-cn", title: "Qwen Token Plan 中国", baseUrl: "https://token-plan.cn-beijing.maas.aliyuncs.com/compatible-mode/v1", api: "openai-completions", keyEnv: "QWEN_TOKEN_PLAN_CN_API_KEY" },
  { name: "qwen-token-plan-individual", title: "Qwen Token Plan 个人版", baseUrl: "https://token-plan.ap-southeast-1.maas.aliyuncs.com/compatible-mode/v1", api: "openai-completions", keyEnv: "QWEN_TOKEN_PLAN_API_KEY" },
  { name: "radius", title: "Radius", baseUrl: "https://radius.pi.dev/v1", api: "openai-completions", keyEnv: "RADIUS_API_KEY" },
  { name: "together", title: "Together AI", baseUrl: "https://api.together.ai/v1", api: "openai-completions", keyEnv: "TOGETHER_API_KEY" },
  { name: "vercel-ai-gateway", title: "Vercel AI Gateway", baseUrl: "https://ai-gateway.vercel.sh", api: "anthropic-messages", keyEnv: "AI_GATEWAY_API_KEY" },
  { name: "xai", title: "xAI", baseUrl: "https://api.x.ai/v1", api: "openai-responses", keyEnv: "XAI_API_KEY" },
  { name: "xiaomi", title: "Xiaomi MiMo", baseUrl: "https://api.xiaomimimo.com/v1", api: "openai-completions", keyEnv: "XIAOMI_API_KEY" },
  { name: "xiaomi-token-plan-ams", title: "Xiaomi Token Plan 欧洲", baseUrl: "https://token-plan-ams.xiaomimimo.com/v1", api: "openai-completions", keyEnv: "XIAOMI_TOKEN_PLAN_AMS_API_KEY" },
  { name: "xiaomi-token-plan-cn", title: "Xiaomi Token Plan 中国", baseUrl: "https://token-plan-cn.xiaomimimo.com/v1", api: "openai-completions", keyEnv: "XIAOMI_TOKEN_PLAN_CN_API_KEY" },
  { name: "xiaomi-token-plan-sgp", title: "Xiaomi Token Plan 新加坡", baseUrl: "https://token-plan-sgp.xiaomimimo.com/v1", api: "openai-completions", keyEnv: "XIAOMI_TOKEN_PLAN_SGP_API_KEY" },
  { name: "zai", title: "Z.ai", baseUrl: "https://api.z.ai/api/coding/paas/v4", api: "openai-completions", keyEnv: "ZAI_API_KEY" },
  { name: "zai-coding-cn", title: "智谱 GLM Coding Plan", baseUrl: "https://open.bigmodel.cn/api/coding/paas/v4", api: "openai-completions", keyEnv: "ZAI_CODING_CN_API_KEY" },
];
