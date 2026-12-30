//! Automation example templates (names, descriptions, trigger labels, and prompts).

pub(super) const ENTRIES: &[(&str, &str)] = &[
    // Template names
    ("Find critical bugs", "查找严重缺陷"),
    ("Scan codebase for vulnerabilities", "扫描代码库安全漏洞"),
    ("Generate docs", "生成文档"),
    ("Add test coverage", "补充测试覆盖"),
    ("Review pull requests", "审查拉取请求"),
    ("Review draft PRs", "审查草稿 PR"),
    ("Audit dependencies", "审计依赖项"),
    ("Scan for secrets", "扫描敏感凭据"),
    ("Triage GitHub issues", "分诊 GitHub 议题"),
    ("Triage new issues", "分诊新议题"),
    ("Watch failing checks", "监控失败检查"),
    ("Weekly changelog", "每周更新日志"),
    ("Repo health check", "仓库健康检查"),
    ("Environment doctor", "环境诊断"),
    // Template descriptions
    (
        "Analyze recent commits for high-severity correctness bugs and submit safe fixes",
        "分析近期提交中的高危正确性缺陷，并提交安全修复",
    ),
    (
        "Review the full repository on a schedule and alert on validated high-impact security issues",
        "定期审查整个仓库，并对经验证的高影响安全问题发出告警",
    ),
    (
        "Create and update developer documentation for recently changed or under-documented code",
        "为近期变更或文档不足的代码创建并更新开发者文档",
    ),
    (
        "Review recent changes and add tests for high-risk logic that lacks adequate coverage",
        "审查近期更改，为缺乏充分覆盖的高风险逻辑补充测试",
    ),
    (
        "When a pull request is opened, review the diff for bugs, regressions, and missing tests",
        "在拉取请求打开时，审查差异中的缺陷、回归和缺失测试",
    ),
    (
        "Give early feedback when a draft pull request is opened so issues are caught before review",
        "在草稿拉取请求打开时尽早提供反馈，以便在正式审查前发现问题",
    ),
    (
        "Check lockfiles and manifests for vulnerable, abandoned, or unexpectedly upgraded packages",
        "检查锁文件和清单中存在漏洞、已弃用或意外升级的依赖包",
    ),
    (
        "Search the working tree and recent history for committed credentials, tokens, and keys",
        "搜索工作树和近期历史中已提交的凭据、令牌和密钥",
    ),
    (
        "When a GitHub issue is opened, inspect the repo and add a concrete reproduction or next step",
        "在 GitHub 议题打开时，检查仓库并补充具体的复现步骤或后续建议",
    ),
    (
        "When a Linear issue is created, inspect the repo and add a concrete reproduction or next step",
        "在 Linear 议题创建时，检查仓库并补充具体的复现步骤或后续建议",
    ),
    (
        "On a weekday morning, run the project's tests and diagnose anything that is already red",
        "在工作日早晨运行项目测试，并诊断已失败的检查项",
    ),
    (
        "Summarize the week's commits into a changelog humans can actually read",
        "将本周提交汇总为清晰易读的更新日志",
    ),
    (
        "Inspect the working tree, stale branches, and obvious project-setup drift on a schedule",
        "定期检查工作树、陈旧分支以及明显的项目配置偏差",
    ),
    (
        "Verify the project still installs and boots from a clean working copy",
        "验证项目仍可从干净的工作副本正常安装并启动",
    ),
    // Template schedule trigger labels (event labels like "Pull request opened" live in workspace.rs)
    ("Weekdays at 09:00", "工作日 09:00"),
    ("Weekdays at 11:00", "工作日 11:00"),
    ("Weekdays at 08:30", "工作日 08:30"),
    ("Monday at 09:00", "周一 09:00"),
    ("Monday at 09:30", "周一 09:30"),
    ("Monday at 10:00", "周一 10:00"),
    ("Friday at 16:00", "周五 16:00"),
    // Template prompts
    (
        "Review recent git history in this repo for high-severity correctness bugs.\n\nFocus on:\n- Logic errors, race conditions, and data loss\n- Broken error handling that can fail silently in production\n- Regressions introduced in the last few days of commits\n\nOnly report issues you can validate from the current code. If a fix is clearly safe and local, implement it. Skip style nits and speculative issues.\n\nAt the end, summarize what you found, what you changed, and anything that still needs a human.",
        "审查本仓库近期的 Git 历史，查找高危正确性缺陷。\n\n重点关注：\n- 逻辑错误、竞态条件和数据丢失\n- 在生产环境中可能静默失败的错误处理\n- 最近几天提交中引入的回归问题\n\n只报告能根据当前代码验证的问题。如果修复明确安全且影响局限，直接实现它。跳过代码风格细节和臆测性问题。\n\n最后总结你发现的问题、所做的更改以及仍需人工处理的事项。",
    ),
    (
        "Perform a security review of this repository.\n\nLook for:\n- Injection, XSS, SSRF, and auth/authz bypasses\n- Secrets, tokens, or credentials committed to the repo\n- Unsafe deserialization, path traversal, and command injection\n- Dependency or config issues that meaningfully increase risk\n\nOnly report issues you can validate with concrete evidence. Do not invent CVEs. Rank findings by impact and include the file path, why it is exploitable, and a recommended fix. Implement safe, local remediations when the change is clearly correct.",
        "对本仓库执行安全审查。\n\n重点排查：\n- 注入、XSS、SSRF 以及认证/鉴权绕过\n- 已提交到仓库的密钥、令牌或凭据\n- 不安全的反序列化、路径遍历和命令注入\n- 显著增加风险的依赖或配置问题\n\n只报告有确凿证据可验证的问题，不要编造 CVE。按影响程度排序，附上文件路径、可利用原因和修复建议。在更改明确正确且安全局限时直接实施修复。",
    ),
    (
        "Update developer documentation for this repo based on recent changes.\n\n- Find APIs, modules, and workflows that are new, renamed, or under-documented\n- Prefer editing existing docs over creating new files\n- Keep the writing concise and accurate; do not invent behavior\n- Include setup, how to run, and the main entry points if those are missing\n\nOpen a concise summary of what docs you changed and why.",
        "根据近期更改更新本仓库的开发者文档。\n\n- 找出新增、重命名或文档不足的 API、模块和工作流\n- 优先编辑现有文档，而非新建文件\n- 保持表述简洁准确，不要臆造行为\n- 如缺少环境配置、运行方式和主要入口说明，一并补齐\n\n最后简要总结你修改了哪些文档及原因。",
    ),
    (
        "Look at recent commits and add tests for high-risk logic that is missing coverage.\n\n- Prefer the project's existing test runner and style\n- Target correctness, edge cases, and regressions — not coverage for its own sake\n- Do not rewrite production code unless a test reveals a clear bug\n- Run the relevant tests and fix anything you break\n\nSummarize which tests you added and which gaps remain.",
        "查看近期提交，为缺少覆盖的高风险逻辑补充测试。\n\n- 优先使用项目现有的测试运行器与编码风格\n- 聚焦正确性、边界条件和回归场景，而非为了覆盖率凑数\n- 除非测试暴露明确缺陷，否则不要重写生产代码\n- 运行相关测试并修复所有被破坏的用例\n\n最后总结新增了哪些测试以及仍存在的覆盖缺口。",
    ),
    (
        "Review the newly opened pull request.\n\nCheck for:\n- Correctness bugs and regressions\n- Missing tests for the changed behavior\n- Security or data-loss risks\n- API / contract breakage\n\nLeave a structured review: blockers first, then suggestions. Do not nitpick formatting. If the change is good, say so briefly and note residual risk.",
        "审查新打开的拉取请求。\n\n检查项：\n- 正确性缺陷和回归问题\n- 变更行为缺少对应测试\n- 安全或数据丢失风险\n- API 或契约破坏\n\n提供结构化审查意见：先列阻塞项，再列建议。不要纠结格式细节。如果改动良好，简要说明并指出残留风险。",
    ),
    (
        "A draft pull request was opened. Give early, high-signal feedback.\n\nFocus on direction, missing tests, and likely bugs — not polish. Call out anything that will be expensive to change later. Keep the review short and specific to the diff.",
        "有一个草稿拉取请求已打开，请尽早提供高价值反馈。\n\n重点关注整体方向、缺失测试和潜在缺陷，而非细节打磨。指出后续修改成本较高的设计问题。保持反馈简短，并紧扣本次差异。",
    ),
    (
        "Audit this repo's dependencies.\n\n- Inspect lockfiles and package manifests for vulnerable, unused, or unexpectedly upgraded packages\n- Confirm findings against the project's current tooling (npm, cargo, etc.)\n- Only propose upgrades or removals you can justify\n- Do not bump majors unless the current version is unsafe and the upgrade is clearly required\n\nReport what is risky, what you changed, and what still needs a human.",
        "审计本仓库的依赖项。\n\n- 检查锁文件和包清单中存在漏洞、未使用或意外升级的依赖\n- 结合项目当前工具链（npm、cargo 等）核实结果\n- 只提出有充分依据的升级或移除建议\n- 除非当前版本存在安全风险且明确需要，否则不要升级主版本\n\n最后报告存在的风险、你所做的更改以及仍需人工决策的事项。",
    ),
    (
        "Scan the working tree and recent git history for secrets.\n\nLook for API keys, tokens, private keys, .env files, and credentials in config. If you find a real secret, do not echo the full value. Report the file and a redacted snippet, explain why it is sensitive, and recommend rotation plus a git-history cleanup if it was committed.",
        "扫描工作树和近期 Git 历史中的敏感凭据。\n\n排查配置中的 API 密钥、令牌、私钥、.env 文件和其他凭据。若发现真实密钥，切勿回显完整明文；请报告文件路径和脱敏片段，说明其敏感原因，并建议轮换密钥，如已提交则补充 Git 历史清理建议。",
    ),
    (
        "A new GitHub issue was opened. Triage it against this repo.\n\n- Reproduce or locate the relevant code if the report is specific enough\n- Label the severity in your summary (blocker / bug / request / unclear)\n- Add a concrete next step: file paths, likely cause, or the missing information\n- Do not implement a large fix unless the issue is clearly a small, validated bug",
        "有一个新的 GitHub 议题已打开，请结合本仓库进行分诊。\n\n- 若描述足够具体，尝试复现或定位相关代码\n- 在总结中标注严重级别（阻塞 / 缺陷 / 需求 / 不明确）\n- 给出具体下一步：涉及文件路径、可能原因或缺失信息\n- 除非明确是经验证的小型缺陷，否则不要实施大规模修复",
    ),
    (
        "A new Linear issue was created. Triage it against this repo.\n\n- Reproduce or locate the relevant code if the report is specific enough\n- Label the severity in your summary (blocker / bug / request / unclear)\n- Add a concrete next step: file paths, likely cause, or the missing information\n- Do not implement a large fix unless the issue is clearly a small, validated bug",
        "有一个新的 Linear 议题已创建，请结合本仓库进行分诊。\n\n- 若描述足够具体，尝试复现或定位相关代码\n- 在总结中标注严重级别（阻塞 / 缺陷 / 需求 / 不明确）\n- 给出具体下一步：涉及文件路径、可能原因或缺失信息\n- 除非明确是经验证的小型缺陷，否则不要实施大规模修复",
    ),
    (
        "Run the project's existing test / lint / typecheck commands.\n\nIf something fails:\n- Identify the first real failure, not the cascade\n- Fix it if the cause is local and obvious\n- Otherwise write a short diagnosis with the command, the error, and the suspected file\n\nDo not add new test infrastructure. Do not \"fix\" flakes by weakening assertions.",
        "运行项目现有的测试、代码检查与类型检查命令。\n\n如果出现失败：\n- 定位首个真正的失败原因，而非连锁报错\n- 若原因局限且明确，直接修复\n- 否则撰写简短诊断，列出执行命令、错误信息与疑似文件\n\n不要新增测试基础设施，也不要通过弱化断言来“修复”不稳定测试。",
    ),
    (
        "Write a concise changelog for this repo covering the last 7 days of commits.\n\nGroup by user-facing changes, fixes, and internal work. Skip noise (formatting, lockfile-only, merge commits). Use the project's existing changelog or docs style if one exists; otherwise write a short markdown summary. Do not invent features that are not in the commits.",
        "为本仓库编写涵盖最近 7 天提交的简洁更新日志。\n\n按面向用户的更改、修复和内部改进分组。跳过噪音提交（仅格式化、仅锁文件更新、合并提交）。若项目已有更新日志或文档风格则沿用之，否则输出简短 Markdown 摘要。不要虚构提交中不存在的功能。",
    ),
    (
        "Do a repo health check.\n\n- Working tree cleanliness and leftover build artifacts that should be gitignored\n- README / setup instructions that no longer match the project\n- Obvious CI, lint, or typecheck config drift\n- Stale or broken scripts in package.json / Makefile / justfile\n\nFix the small, clearly correct issues. Report the rest with file paths. Do not do a broad refactor.",
        "执行仓库健康检查。\n\n- 检查工作树是否整洁，以及应加入 .gitignore 的残留构建产物\n- 检查与项目现状不再一致的 README 或安装配置说明\n- 检查明显的 CI、lint 或类型检查配置偏差\n- 检查 package.json / Makefile / justfile 中过时或失效的脚本\n\n修复明确且影响较小的问题，其余问题连同文件路径一并报告。不要进行大范围重构。",
    ),
    (
        "Verify this project still sets up cleanly.\n\nFollow the README / documented install steps as closely as possible. Note any missing prerequisites, broken scripts, or docs that don't match reality. Fix small doc or script issues. Do not change application architecture.\n\nEnd with a pass/fail and the exact commands you ran.",
        "验证本项目仍能干净地完成安装配置。\n\n尽可能严格按照 README 或文档中的安装步骤执行。记录缺失的前置依赖、失效脚本或与实际情况不符的文档。修复小范围文档或脚本问题，不要改动应用架构。\n\n最后给出通过/失败结论，并附上你实际运行的完整命令。",
    ),
];
