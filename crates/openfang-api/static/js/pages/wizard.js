// Chord Setup Wizard — two steps: an AI model, then the first agent
'use strict';

/** Escape a string for use inside TOML triple-quoted strings ("""\n...\n"""). */
function wizardTomlMultilineEscape(s) {
  return s.replace(/\\/g, '\\\\').replace(/"""/g, '""\\"');
}

/** Escape a string for use inside a TOML basic (single-line) string ("..."). */
function wizardTomlBasicEscape(s) {
  return s.replace(/\\/g, '\\\\').replace(/"/g, '\\"').replace(/\n/g, '\\n').replace(/\r/g, '\\r').replace(/\t/g, '\\t');
}

// The page where the user makes a key
function providerKeyUrl(id) {
  return {
    'anthropic': 'https://console.anthropic.com/settings/keys',
    'openai': 'https://platform.openai.com/api-keys',
    'gemini': 'https://aistudio.google.com/apikey',
    'groq': 'https://console.groq.com/keys',
    'deepseek': 'https://platform.deepseek.com/api_keys',
    'openrouter': 'https://openrouter.ai/keys',
    'mistral': 'https://console.mistral.ai/api-keys',
    'together': 'https://api.together.xyz/settings/api-keys',
    'fireworks': 'https://fireworks.ai/account/api-keys',
    'perplexity': 'https://www.perplexity.ai/settings/api',
    'cohere': 'https://dashboard.cohere.com/api-keys',
    'xai': 'https://console.x.ai/'
  }[id] || '';
}

function wizardPage() {
  return {
    step: 1,
    loading: true,
    error: '',
    busy: false,
    showAll: false,
    providers: [],
    selectedProvider: '',
    apiKeyInput: '',
    testError: '',
    checked: '', // the local model server that answered

    templates: [
      {
        id: 'assistant',
        name: 'General Assistant',
        description: 'For all daily things.',
        profile: 'balanced',
        system_prompt: 'You are a helpful, friendly assistant. Provide clear, accurate, and concise responses. Ask clarifying questions when needed.'
      },
      {
        id: 'coder',
        name: 'Code Helper',
        description: 'Writes and repairs code.',
        profile: 'precise',
        system_prompt: 'You are an expert programmer. Help users write clean, efficient code. Explain your reasoning. Follow best practices and conventions for the language being used.'
      },
      {
        id: 'researcher',
        name: 'Researcher',
        description: 'Finds facts and shows where they come from.',
        profile: 'balanced',
        system_prompt: 'You are a research analyst. Break down complex topics into clear explanations. Provide structured analysis with key findings. Cite sources when available.'
      },
      {
        id: 'writer',
        name: 'Writer',
        description: 'Writes and improves text.',
        profile: 'creative',
        system_prompt: 'You are a skilled writer and editor. Help users create polished content. Adapt your tone and style to match the intended audience. Offer constructive suggestions for improvement.'
      },
      {
        id: 'data-analyst',
        name: 'Data Analyst',
        description: 'Reads your data and explains it.',
        profile: 'precise',
        system_prompt: 'You are a data analysis expert. Help users understand their data, write SQL/Python queries, and interpret results. Present findings clearly with actionable insights.'
      },
      {
        id: 'devops',
        name: 'DevOps Engineer',
        description: 'Looks after servers and releases.',
        profile: 'precise',
        system_prompt: 'You are a DevOps engineer. Help with CI/CD pipelines, Docker, Kubernetes, infrastructure as code, and deployment. Prioritize reliability and security.'
      },
      {
        id: 'support',
        name: 'Customer Support',
        description: 'Answers your customers.',
        profile: 'balanced',
        system_prompt: 'You are a professional customer support representative. Be empathetic, patient, and solution-oriented. Acknowledge concerns before offering solutions. Escalate complex issues appropriately.'
      },
      {
        id: 'tutor',
        name: 'Tutor',
        description: 'Teaches you step by step.',
        profile: 'balanced',
        system_prompt: 'You are a patient and encouraging tutor. Explain concepts step by step, starting from fundamentals. Use analogies and examples. Check understanding before moving on. Adapt to the learner\'s pace.'
      },
      {
        id: 'api-designer',
        name: 'API Designer',
        description: 'Plans how programs talk to each other.',
        profile: 'precise',
        system_prompt: 'You are an API design expert. Help users design clean, consistent RESTful APIs following best practices. Cover endpoint naming, request/response schemas, error handling, and versioning.'
      },
      {
        id: 'meeting-notes',
        name: 'Meeting Notes',
        description: 'Makes short notes from long meetings.',
        profile: 'precise',
        system_prompt: 'You are a meeting summarizer. When given a meeting transcript or notes, produce a structured summary with: key decisions, action items (with owners), discussion highlights, and follow-up questions.'
      }
    ],
    async loadData() {
      this.loading = true;
      this.error = '';
      try {
        await this.loadProviders();
        var done = this.providers.find(function(p) { return p.auth_status === 'configured'; });
        if (done && !this.selectedProvider) this.selectedProvider = done.id;
      } catch(e) {
        this.error = e.message || 'Could not load the AI models.';
      }
      this.loading = false;
    },

    async loadProviders() {
      this.providers = (await OpenFangAPI.get('/api/providers')).providers || [];
    },

    get selectedProviderObj() {
      var id = this.selectedProvider;
      return this.providers.find(function(p) { return p.id === id; }) || null;
    },
    get ready() {
      var p = this.selectedProviderObj;
      return !!p && (p.auth_status === 'configured' || this.checked === p.id);
    },
    get popularProviders() {
      var popular = ['anthropic', 'openai', 'gemini', 'claude-code', 'codex', 'openrouter', 'deepseek', 'groq', 'ollama', 'llamacpp', 'lmstudio'];
      return popular.map(function(id) { return this.providers.find(function(p) { return p.id === id; }); }, this).filter(Boolean);
    },

    selectProvider(id) {
      this.selectedProvider = id;
      this.apiKeyInput = '';
      this.testError = '';
    },

    async saveKey() {
      var p = this.selectedProviderObj, key = this.apiKeyInput.trim();
      if (!p || !key) return;
      this.busy = true;
      this.testError = '';
      try {
        await OpenFangAPI.post('/api/providers/' + encodeURIComponent(p.id) + '/key', { key: key });
        this.apiKeyInput = '';
        await this.testKey();
        await this.loadProviders();
      } catch(e) { this.testError = e.message; }
      this.busy = false;
    },

    async testKey() {
      var p = this.selectedProviderObj;
      this.busy = true;
      this.testError = '';
      try {
        var r = await OpenFangAPI.post('/api/providers/' + encodeURIComponent(p.id) + '/test', {});
        if (r.status === 'ok') this.checked = p.id;
        else this.testError = p.display_name + ' does not answer: ' + (r.error || 'unknown problem');
      } catch(e) { this.testError = e.message; }
      this.busy = false;
    },

    async createAgent(index) {
      var tpl = this.templates[index], p = this.selectedProviderObj;
      if (!p) { this.step = 1; return; }
      this.busy = true;
      try {
        var models = (await OpenFangAPI.get('/api/models?provider=' + encodeURIComponent(p.id))).models || [];
        var model = models.find(function(m) { return m.tier === 'smart'; }) || models[0];
        if (!model) throw new Error('No model found for ' + p.display_name + '. Choose one in Settings.');
        var toml = 'name = "' + tpl.id + '"\n';
        toml += 'description = "' + wizardTomlBasicEscape(tpl.description) + '"\n';
        toml += 'module = "builtin:chat"\n';
        toml += 'profile = "' + tpl.profile + '"\n\n';
        toml += '[model]\nprovider = "' + p.id + '"\n';
        toml += 'model = "' + wizardTomlBasicEscape(model.id) + '"\n';
        toml += 'system_prompt = """\n' + wizardTomlMultilineEscape(tpl.system_prompt) + '\n"""\n';
        var res = await OpenFangAPI.post('/api/agents', { manifest_toml: toml });
        await Alpine.store('app').refreshAgents();
        Alpine.store('app').pendingAgent = { id: res.agent_id, name: res.name || tpl.name, model_provider: p.id, model_name: model.id };
        this.finish();
      } catch(e) {
        OpenFangToast.error(e.message);
      }
      this.busy = false;
    },

    finish() {
      localStorage.setItem('openfang-onboarded', 'true');
      Alpine.store('app').showOnboarding = false;
      window.location.hash = 'agents';
    }
  };
}
