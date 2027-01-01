//! Vaults are set up once (ADR-084). `Vault.Empty` writes zero over what a vault holds, and the
//! coins it held could never be reached again, so it is allowed only in the constructor and only
//! before anything can be in the vault.
//!
//! ```text
//! A2015  'Vault.Empty' is only for the constructor. Here it would lose the coins in 'safe'.
//! A2016  'safe' may already hold coins here, and 'Vault.Empty' would lose them.
//! ```
//!
//! [`aletheia_vm::vaults_start_empty`] applies the same rule to the package.

use std::collections::BTreeSet;

use crate::ast::{Directive, RoutineKind};
use crate::diagnostics::Diagnostics;
use crate::hir::{Builtin, Expr, ExprKind, Method, Place, Program, RoutineDef, Stmt, StmtKind};

struct Walk<'a> {
    program: &'a Program,
    diagnostics: &'a mut Diagnostics,
    constructor: bool,
    /// Loops around the current statement.
    loops: usize,
    /// Vaults that may have been paid into by now.
    filled: BTreeSet<u16>,
    /// Routines already followed.
    followed: BTreeSet<u16>,
    /// False inside a routine the constructor calls, which is checked on its own.
    reporting: bool,
}

impl Walk<'_> {
    fn follow(&mut self, routine: u16) {
        if !self.followed.insert(routine) {
            return;
        }
        let program = self.program;
        let Some(routine) = program.routines.get(usize::from(routine)) else {
            return;
        };
        let reporting = std::mem::replace(&mut self.reporting, false);
        self.stmts(&routine.body);
        self.reporting = reporting;
    }

    fn place(&mut self, place: &Place) {
        match place {
            Place::Local(_) | Place::Storage(_) => {}
            Place::Field(inner, _) => self.place(inner),
            Place::Index(inner, index) => {
                self.place(inner);
                self.expr(index);
            }
        }
    }

    fn exprs(&mut self, exprs: &[Expr]) {
        for e in exprs {
            self.expr(e);
        }
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Int(_)
            | ExprKind::Bool(_)
            | ExprKind::Text(_)
            | ExprKind::Move(_)
            | ExprKind::EnumVariant { .. }
            | ExprKind::Nothing => {}
            ExprKind::Read(place) => self.place(place),
            ExprKind::Some(inner)
            | ExprKind::Convert(inner)
            | ExprKind::Unary(_, inner)
            | ExprKind::Retype(inner) => self.expr(inner),
            ExprKind::Binary(_, l, r) => {
                self.expr(l);
                self.expr(r);
            }
            ExprKind::Builtin { args, .. } | ExprKind::RecordValue { fields: args, .. } => {
                self.exprs(args);
            }
            ExprKind::Transfer { coins, to } => {
                self.expr(coins);
                self.expr(to);
            }
            ExprKind::Method { op, receiver, args } => {
                self.place(receiver);
                self.exprs(args);
                if *op == Method::VaultDeposit {
                    self.filled.extend(receiver.storage_root());
                }
            }
            ExprKind::Call { routine, args } => {
                self.exprs(args);
                self.follow(*routine);
            }
            ExprKind::ContractCall { target, args, .. } => {
                self.expr(target);
                self.exprs(args);
                // The other contract can call back into these.
                let program = self.program;
                for (index, routine) in (0u16..).zip(&program.routines) {
                    if routine.has(Directive::Reentrant) {
                        self.follow(index);
                    }
                }
            }
        }
    }

    fn reset(&mut self, slot: u16, value: &Expr) {
        if !self.reporting {
            return;
        }
        let vault = self
            .program
            .storage
            .get(usize::from(slot))
            .map_or("?", |s| s.name.as_str());
        if !self.constructor {
            let message = format!(
                "'Vault.Empty' is only for the constructor. Here it would lose the coins in '{vault}'. To take them out, use '{vault}.withdrawAll'."
            );
            self.diagnostics.error("A2015", value.span, message);
        } else if self.loops > 0 || self.filled.contains(&slot) {
            let message = format!(
                "'{vault}' may already hold coins here, and 'Vault.Empty' would lose them. Set it once, before anything is paid in."
            );
            self.diagnostics.error("A2016", value.span, message);
        }
    }

    fn stmts(&mut self, body: &[Stmt]) {
        for stmt in body {
            self.stmt(stmt);
        }
    }

    fn repeated(&mut self, body: &[Stmt]) {
        self.loops = self.loops.saturating_add(1);
        self.stmts(body);
        self.loops = self.loops.saturating_sub(1);
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match &stmt.kind {
            StmtKind::Assign { place, value } => {
                self.place(place);
                self.expr(value);
                if let (
                    Place::Storage(slot),
                    ExprKind::Builtin {
                        op: Builtin::VaultEmpty,
                        ..
                    },
                ) = (place, &value.kind)
                {
                    self.reset(*slot, value);
                }
            }
            StmtKind::Eval(e) => self.expr(e),
            StmtKind::If {
                cond,
                then,
                otherwise,
            } => {
                self.expr(cond);
                self.stmts(then);
                self.stmts(otherwise);
            }
            StmtKind::Case {
                subject,
                arms,
                otherwise,
            } => {
                self.expr(subject);
                for (_, body) in arms {
                    self.stmts(body);
                }
                self.stmts(otherwise);
            }
            StmtKind::ForRange { from, to, body, .. } => {
                self.expr(from);
                self.expr(to);
                self.repeated(body);
            }
            StmtKind::ForEach {
                collection, body, ..
            } => {
                self.expr(collection);
                self.repeated(body);
            }
            StmtKind::While { cond, body, .. } => {
                self.expr(cond);
                self.repeated(body);
            }
            StmtKind::Require { cond, .. } => self.expr(cond),
            StmtKind::Emit { args, .. } => self.exprs(args),
            StmtKind::Fail(_) | StmtKind::Exit => {}
        }
    }
}

fn routine(program: &Program, routine: &RoutineDef, diagnostics: &mut Diagnostics) {
    Walk {
        program,
        diagnostics,
        constructor: routine.kind == RoutineKind::Constructor,
        loops: 0,
        filled: BTreeSet::new(),
        followed: BTreeSet::new(),
        reporting: true,
    }
    .stmts(&routine.body);
}

pub fn check(program: &Program, diagnostics: &mut Diagnostics) {
    for each in &program.routines {
        routine(program, each, diagnostics);
    }
}
