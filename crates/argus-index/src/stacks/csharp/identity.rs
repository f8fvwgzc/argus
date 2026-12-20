//! The users and roles of ASP.NET Core Identity: `IdentityDbContext<AppUser>` has
//! their tables, `UserManager<AppUser>` reads and writes them.

use super::fluent::Draft;
use super::names::Class;
use super::queries::without_async;
use super::syntax::{Chain, Type};
use super::walk::Reader;

/// The sets of an `IdentityDbContext<User, Role, Key, UserClaim, UserRole,
/// UserLogin, RoleClaim, UserToken>`: the place of the type, the set and its table.
const SETS: &[(usize, &str, &str)] = &[
    (0, "Users", "AspNetUsers"),
    (1, "Roles", "AspNetRoles"),
    (3, "UserClaims", "AspNetUserClaims"),
    (4, "UserRoles", "AspNetUserRoles"),
    (5, "UserLogins", "AspNetUserLogins"),
    (6, "RoleClaims", "AspNetRoleClaims"),
    (7, "UserTokens", "AspNetUserTokens"),
];

/// Services over the rows of the class in their first type argument.
const SERVICES: &[&str] = &["UserManager", "RoleManager", "SignInManager"];

/// What of them looks a row up. Many other calls only look at the one they get.
const READS: &[&str] = &[
    "ExternalLoginSignIn",
    "FindByEmail",
    "FindById",
    "FindByLogin",
    "FindByName",
    "GetTwoFactorAuthenticationUser",
    "GetUser",
    "GetUsersForClaim",
    "GetUsersInRole",
    "PasswordSignIn",
    "RoleExists",
];

/// What of them saves the row it gets.
const WRITES: &[&str] = &[
    "AccessFailed",
    "AddClaim",
    "AddClaims",
    "AddLogin",
    "AddPassword",
    "AddToRole",
    "AddToRoles",
    "ChangeEmail",
    "ChangePassword",
    "ChangePhoneNumber",
    "ConfirmEmail",
    "Create",
    "Delete",
    "RemoveClaim",
    "RemoveClaims",
    "RemoveFromRole",
    "RemoveFromRoles",
    "RemoveLogin",
    "RemovePassword",
    "ReplaceClaim",
    "ResetAccessFailedCount",
    "ResetPassword",
    "SetEmail",
    "SetLockoutEnabled",
    "SetLockoutEndDate",
    "SetPhoneNumber",
    "SetRoleName",
    "SetTwoFactorEnabled",
    "SetUserName",
    "Update",
    "UpdateSecurityStamp",
];

impl<'a> Reader<'_, 'a> {
    /// The sets a context has from `IdentityDbContext`.
    pub(super) fn identity_sets(&self, class: &Class<'a>) -> Vec<Draft<'a>> {
        let Some(base) = class.base("IdentityDbContext") else {
            return Vec::new();
        };
        // Older versions have another order behind the first two.
        let is_whole = base.args.len() == 8;
        let sets = SETS.iter().filter(|(at, ..)| *at < 2 || is_whole);
        sets.filter_map(|(at, set, table)| {
            let entity = Type::of(self.src, *base.args.get(*at)?).name;
            let is_class = !entity.is_empty() && !self.names.type_parameters.contains(entity);
            is_class.then(|| Draft::by_rule(self.frame().symbol, set, entity, table, class.node))
        })
        .collect()
    }

    /// `userManager.FindByNameAsync(name)`, `userManager.Users.Where(...)`. False
    /// when the chain is about something else.
    pub(super) fn identity_chain(&mut self, chain: &Chain<'a>) -> bool {
        let (_, first) = self.start(chain);
        let Some(link) = chain.links.get(first) else {
            return false;
        };
        let on = self.receiver(chain, first).ty;
        if !SERVICES.contains(&on.name) {
            return false;
        }
        let entity = on.arg(self.src, 0);
        let name = without_async(link.name);
        let write = WRITES.contains(&name) && link.is_call();
        let read = match link.is_call() {
            true => READS.contains(&name),
            false => matches!(name, "Users" | "Roles"),
        };
        if (read || write) && !entity.is_empty() && !self.names.type_parameters.contains(entity) {
            self.used_row(write, entity, link.node);
        }
        true
    }
}
