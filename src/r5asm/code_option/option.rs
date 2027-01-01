use std::{fmt::Display, ops::Add};

use core_utils::debug::debug_string;
use rust_macro::Accessors;

use crate::r5asm::{code_option::{extension::{Ext, ExtSet, closure}, option_operation::OptionOperation}, r5asm_pest::Rule};

#[derive(Clone, Copy, Debug, Default, Accessors)]
pub struct CodeOption {
    explicit: ExtSet,
    effective: ExtSet,
    ever_enabled: ExtSet,   // for .riscv.attributes at the end
    #[getter(skip)]
    #[setter(skip)]
    relax: Option<bool>,
    pic: bool,
    zcmt_text_words: bool,
    zilsd_enabled: bool,
    zclsd_enabled: bool,
    zfinx_enabled: bool,
    zdinx_enabled: bool,
    zhinx_enabled: bool,
    zhinxmin_enabled: bool,
    rve_enabled: bool,
    rve_disabled: bool,
    #[getter(skip)]
    #[setter(skip)]
    xtheadba: Option<bool>,
    #[getter(skip)]
    #[setter(skip)]
    xtheadbb: Option<bool>,
    operation: Option<OptionOperation>,
}

impl CodeOption {
    pub fn get_relax(&self) -> bool {
        self.relax.unwrap_or(true)
    }

    pub fn set_relax(&mut self, enabled: bool) {
        self.relax = Some(enabled);
    }

    /// Apply one "+zba" / "-v" token. Does not recompute `effective`.
    pub fn apply_arch_ext(&mut self, tok: &str) {
        let add = tok.starts_with('+');
        let name = tok[1..].to_ascii_lowercase();
        let ext = Ext::from_name(&name).expect("grammar guarantees a valid name");
        match ext {
            Ext::Xtheadba => self.xtheadba = Some(add),
            Ext::Xtheadbb => self.xtheadbb = Some(add),
            _ => {}
        }
        if add {
            self.explicit.insert(ext);
            if ext == Ext::E {
                self.explicit.remove(Ext::I);
                self.rve_enabled = true;
                self.rve_disabled = false;
            }
            if ext == Ext::I {
                self.explicit.remove(Ext::E);
                self.rve_enabled = false;
                self.rve_disabled = true;
            }
            if ext == Ext::Zcmt {
                self.zcmt_text_words = true;
            }
            if ext == Ext::Zilsd {
                self.zilsd_enabled = true;
            }
            if ext == Ext::Zclsd {
                self.zclsd_enabled = true;
                self.zilsd_enabled = true;
            }
            if ext == Ext::Zfinx {
                self.zfinx_enabled = true;
            }
            if ext == Ext::Zdinx {
                self.zdinx_enabled = true;
                self.zfinx_enabled = true;
            }
            if ext == Ext::Zhinx {
                self.zhinx_enabled = true;
                self.zhinxmin_enabled = true;
                self.zfinx_enabled = true;
            }
            if ext == Ext::Zhinxmin {
                self.zhinxmin_enabled = true;
                self.zfinx_enabled = true;
            }
        } else {
            self.explicit.remove(ext);
            if ext == Ext::E {
                self.rve_enabled = false;
                self.rve_disabled = true;
            }
            if ext == Ext::Zcmt {
                self.zcmt_text_words = false;
            }
            if ext == Ext::Zilsd {
                self.zilsd_enabled = false;
            }
            if ext == Ext::Zclsd {
                self.zclsd_enabled = false;
            }
            if ext == Ext::Zfinx {
                self.zfinx_enabled = false;
                self.zdinx_enabled = false;
                self.zhinx_enabled = false;
                self.zhinxmin_enabled = false;
            }
            if ext == Ext::Zdinx {
                self.zdinx_enabled = false;
            }
            if ext == Ext::Zhinx {
                self.zhinx_enabled = false;
            }
            if ext == Ext::Zhinxmin && !self.zhinx_enabled {
                self.zhinxmin_enabled = false;
            }
        }
    }

    pub fn has_zcmt_text_words(&self) -> bool {
        self.zcmt_text_words
    }

    pub fn has_zilsd(&self) -> bool {
        self.zilsd_enabled
    }

    pub fn has_zclsd(&self) -> bool {
        self.zclsd_enabled
    }

    pub fn has_zfinx(&self) -> bool {
        self.zfinx_enabled
    }

    pub fn has_zdinx(&self) -> bool {
        self.zdinx_enabled
    }

    pub fn has_zhinx(&self) -> bool {
        self.zhinx_enabled
    }

    pub fn has_zhinxmin(&self) -> bool {
        self.zhinxmin_enabled
    }

    pub fn has_rve(&self) -> bool {
        self.rve_enabled
    }

    pub fn recompute(&mut self, xlen: u8) {
        self.effective = closure(self.explicit, xlen);
        self.ever_enabled.union(&self.effective);
    }

    /// Handle the whole `option_arch` pair: apply every token, then recompute once.
    pub fn apply_option_arch(&mut self, pair: &pest::iterators::Pair<Rule>, xlen: u8) {
        for p in pair.clone().into_inner() {
            if p.as_rule() == Rule::arch_ext {
                self.apply_arch_ext(p.as_str());
            }
        }
        
        self.recompute(xlen);
    }

    /// Add the compact extension to the explicit set.
    pub fn add_compact(&mut self) {
        self.explicit.insert(Ext::C);
    }

    /// Remove the compact extension from the explicit set.
    pub fn remove_compact(&mut self) {
        self.explicit.remove(Ext::C);
    }

    /// Check if the effective set contains the given extension.
    pub fn contains_extension(&self, ext: Ext) -> bool {
        self.effective.has(ext)
    }

    /// Check if the effective set is empty.
    pub fn is_effective_empty(&self) -> bool {
        self.effective.is_empty()
    }

    /// Create an empty `CodeOption` with default values.
    pub fn empty() -> Self {
        Self {
            explicit: ExtSet::default(),
            effective: ExtSet::default(),
            ever_enabled: ExtSet::default(),
            relax: None,
            pic: false,
            zcmt_text_words: false,
            zilsd_enabled: false,
            zclsd_enabled: false,
            zfinx_enabled: false,
            zdinx_enabled: false,
            zhinx_enabled: false,
            zhinxmin_enabled: false,
            rve_enabled: false,
            rve_disabled: false,
            xtheadba: None,
            xtheadbb: None,
            operation: None,
        }
    }
}

impl Display for CodeOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let operation = match &self.operation {
            Some(op) => op.to_string(),
            None => "None".to_string(),
        };
        
        write!(f, "explicit: {}, effective: {}, ever_enabled: {}, relax: {}, pic: {}, operation: {operation}", 
            self.explicit, self.effective, self.ever_enabled, self.get_relax(), self.pic)
    }
}

impl Add for CodeOption {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        let mut result = self.clone();
        result.explicit.union(&other.explicit);
        result.effective.union(&other.effective);
        result.ever_enabled.union(&other.ever_enabled);
        for (ext, state, change) in [
            (Ext::Xtheadba, &mut result.xtheadba, other.xtheadba),
            (Ext::Xtheadbb, &mut result.xtheadbb, other.xtheadbb),
        ] {
            if let Some(enabled) = change {
                *state = Some(enabled);
                if !enabled {
                    result.explicit.remove(ext);
                    result.effective.remove(ext);
                }
            }
        }
        result.relax = other.relax.or(result.relax);
        result.pic |= other.pic;
        result.zcmt_text_words |= other.zcmt_text_words;
        result.zilsd_enabled |= other.zilsd_enabled;
        result.zclsd_enabled |= other.zclsd_enabled;
        result.zfinx_enabled |= other.zfinx_enabled;
        result.zdinx_enabled |= other.zdinx_enabled;
        result.zhinx_enabled |= other.zhinx_enabled;
        result.zhinxmin_enabled |= other.zhinxmin_enabled;
        if other.rve_disabled {
            result.rve_enabled = false;
            result.rve_disabled = true;
        } else if other.rve_enabled {
            result.rve_enabled = true;
            result.rve_disabled = false;
        }
        result.operation = other.operation;
        result
    }
}