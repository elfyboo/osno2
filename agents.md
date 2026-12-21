GLOBAL CODE STANDARDS
---

1. "YAGNI": Don't build It until you need it. (YAGNI = You Aren't Going to Need It).
2. "DRY": Extract patterns after second duplication, not before. 
3. "Fail Fast": Explicit errors beat silent failures.
4. "Simple First": Write the obvious solution, optimize only if needed. 
5. "Delete Aggressively": less code, fewer bugs. 
6. "Semantic Naming": Always name variables, parameters, and API endpoints with verbose, self-docusentIng names that optimize for omprehension by both humans and LLMs, rather than focusing on brevity. (e.g., wait_until_cvs_is_saved=true' vs 'wait=true') 

# Rust Language Instructions

1. At the root of this repository, if no `docs/` directory exists, create one.
2. When asked to create documentation, generate both a `.jsonc` topology manifest and a D2 diagram (`.d2`). Place both files in the `docs/` directory.
3. Leave clean, module-level Rust documentation (`//!`) in your code.
4. Ensure all documentation is precise and human-readable.