//! Script blocks for interface movies: empty classes that only name a
//! sprite, written the way the game's own compiler writes them. Each class
//! has a script of its own whose initialiser pushes the base classes as
//! scopes, makes the class and stores it; its static initialiser and
//! constructor do nothing but call up.

/// The block's minor version.
const MINOR: u16 = 16;

/// The block's major version.
const MAJOR: u16 = 46;

/// A package namespace.
const PACKAGE: u8 = 0x16;

/// A protected namespace.
const PROTECTED: u8 = 0x18;

/// A qualified name.
const QNAME: u8 = 0x07;

/// A class trait.
const CLASS_TRAIT: u8 = 0x04;

/// A sealed class with a protected namespace of its own.
const SEALED_PROTECTED: u8 = 0x09;

/// `getlocal_0`.
const GET_LOCAL_0: u8 = 0xD0;

/// `pushscope`.
const PUSH_SCOPE: u8 = 0x30;

/// `popscope`.
const POP_SCOPE: u8 = 0x1D;

/// `findpropstrict`.
const FIND_PROP_STRICT: u8 = 0x5D;

/// `getlex`.
const GET_LEX: u8 = 0x60;

/// `newclass`.
const NEW_CLASS: u8 = 0x58;

/// `initproperty`.
const INIT_PROPERTY: u8 = 0x68;

/// `constructsuper`.
const CONSTRUCT_SUPER: u8 = 0x49;

/// `returnvoid`.
const RETURN_VOID: u8 = 0x47;

/// A class name: its package and its own name.
pub type Name<'a> = (&'a str, &'a str);

/// The constant pool being written: strings, namespaces and names, each
/// kept once, by index.
#[derive(Debug, Default)]
struct Pool {
    /// Strings, from index 1.
    strings: Vec<String>,
    /// Namespaces: their kind and string, from index 1.
    namespaces: Vec<(u8, u32)>,
    /// Qualified names: their namespace and string, from index 1.
    names: Vec<(u32, u32)>,
}

impl Pool {
    /// The index of `text`, added when new.
    fn string(&mut self, text: &str) -> u32 {
        index_of(&mut self.strings, text.to_owned())
    }

    /// The index of the namespace of `kind` named `text`.
    fn namespace(&mut self, kind: u8, text: &str) -> u32 {
        let name = self.string(text);
        index_of(&mut self.namespaces, (kind, name))
    }

    /// The index of `package`'s `name`.
    fn qname(&mut self, (package, name): Name<'_>) -> u32 {
        let namespace = self.namespace(PACKAGE, package);
        let name = self.string(name);
        index_of(&mut self.names, (namespace, name))
    }
}

/// The 1-based index of `value` in `list`, added at the end when new.
fn index_of<T: PartialEq>(list: &mut Vec<T>, value: T) -> u32 {
    let at = list
        .iter()
        .position(|known| *known == value)
        .unwrap_or_else(|| {
            list.push(value);
            list.len() - 1
        });
    u32::try_from(at + 1).unwrap_or(u32::MAX)
}

/// Writes `value` as a variable-length 30-bit integer.
fn u30(out: &mut Vec<u8>, mut value: u32) {
    loop {
        let low = u8::try_from(value & 0x7F).unwrap_or(0);
        value >>= 7;
        if value == 0 {
            out.push(low);
            return;
        }
        out.push(low | 0x80);
    }
}

/// Writes a count of `length` entries the pool numbers from 1.
fn pool_count(out: &mut Vec<u8>, length: usize) {
    let count = if length == 0 { 0 } else { length + 1 };
    u30(out, u32::try_from(count).unwrap_or(u32::MAX));
}

/// One method body: its method, stack, locals, scope depths and code.
struct Body {
    /// The method it belongs to.
    method: u32,
    /// The most values on its stack.
    stack: u32,
    /// Its locals.
    locals: u32,
    /// The scope depth on entry.
    first_scope: u32,
    /// The deepest scope it reaches.
    last_scope: u32,
    /// Its code.
    code: Vec<u8>,
}

/// Writes the constant pool: no numbers, then the strings, namespaces and
/// qualified names.
fn write_pool(out: &mut Vec<u8>, pool: &Pool) {
    u30(out, 0);
    u30(out, 0);
    u30(out, 0);
    pool_count(out, pool.strings.len());
    for text in &pool.strings {
        u30(out, u32::try_from(text.len()).unwrap_or(u32::MAX));
        out.extend(text.as_bytes());
    }
    pool_count(out, pool.namespaces.len());
    for &(kind, name) in &pool.namespaces {
        out.push(kind);
        u30(out, name);
    }
    u30(out, 0);
    pool_count(out, pool.names.len());
    for &(namespace, name) in &pool.names {
        out.push(QNAME);
        u30(out, namespace);
        u30(out, name);
    }
}

/// Writes the method bodies, each without exceptions or traits.
fn write_bodies(out: &mut Vec<u8>, bodies: &[Body]) {
    u30(out, u32::try_from(bodies.len()).unwrap_or(u32::MAX));
    for body in bodies {
        u30(out, body.method);
        u30(out, body.stack);
        u30(out, body.locals);
        u30(out, body.first_scope);
        u30(out, body.last_scope);
        u30(out, u32::try_from(body.code.len()).unwrap_or(u32::MAX));
        out.extend(&body.code);
        u30(out, 0);
        u30(out, 0);
    }
}

/// A script block declaring, for each of `names`, an empty class of that
/// name extending the last of `bases`; `bases` is its whole chain of base
/// classes from `Object` down.
#[must_use]
pub fn classes(names: &[Name<'_>], bases: &[Name<'_>]) -> Vec<u8> {
    let mut pool = Pool::default();
    let chain: Vec<u32> = bases.iter().map(|&base| pool.qname(base)).collect();
    let depth = u32::try_from(chain.len()).unwrap_or(u32::MAX);
    let parent = chain.last().copied().unwrap_or(0);
    let mut instances = Vec::new();
    let mut statics = Vec::new();
    let mut scripts = Vec::new();
    let mut bodies = Vec::new();
    let mut method = 0u32;
    for (class, &(package, name)) in (0u32..).zip(names) {
        let qname = pool.qname((package, name));
        let protected = pool.namespace(PROTECTED, &format!("{package}:{name}"));
        let (static_init, constructor, script_init) = (method, method + 1, method + 2);
        method += 3;
        instances.push((qname, protected, constructor));
        statics.push(static_init);
        bodies.push(Body {
            method: static_init,
            stack: 1,
            locals: 1,
            first_scope: depth + 2,
            last_scope: depth + 3,
            code: vec![GET_LOCAL_0, PUSH_SCOPE, RETURN_VOID],
        });
        bodies.push(Body {
            method: constructor,
            stack: 1,
            locals: 1,
            first_scope: depth + 3,
            last_scope: depth + 4,
            code: vec![
                GET_LOCAL_0,
                PUSH_SCOPE,
                GET_LOCAL_0,
                CONSTRUCT_SUPER,
                0,
                RETURN_VOID,
            ],
        });
        let mut code = vec![GET_LOCAL_0, PUSH_SCOPE, FIND_PROP_STRICT];
        u30(&mut code, qname);
        for &base in &chain {
            code.push(GET_LEX);
            u30(&mut code, base);
            code.push(PUSH_SCOPE);
        }
        code.push(GET_LEX);
        u30(&mut code, parent);
        code.push(NEW_CLASS);
        u30(&mut code, class);
        code.extend(std::iter::repeat_n(POP_SCOPE, chain.len()));
        code.push(INIT_PROPERTY);
        u30(&mut code, qname);
        code.push(RETURN_VOID);
        bodies.push(Body {
            method: script_init,
            stack: 2,
            locals: 1,
            first_scope: 1,
            last_scope: depth + 2,
            code,
        });
        scripts.push((script_init, qname, class));
    }
    let mut out = Vec::with_capacity(names.len() * 96 + 256);
    out.extend(MINOR.to_le_bytes());
    out.extend(MAJOR.to_le_bytes());
    write_pool(&mut out, &pool);
    u30(&mut out, method);
    for _ in 0..method {
        out.extend([0, 0, 0, 0]);
    }
    u30(&mut out, 0);
    u30(&mut out, u32::try_from(instances.len()).unwrap_or(u32::MAX));
    for &(qname, protected, constructor) in &instances {
        u30(&mut out, qname);
        u30(&mut out, parent);
        out.push(SEALED_PROTECTED);
        u30(&mut out, protected);
        u30(&mut out, 0);
        u30(&mut out, constructor);
        u30(&mut out, 0);
    }
    for &static_init in &statics {
        u30(&mut out, static_init);
        u30(&mut out, 0);
    }
    u30(&mut out, u32::try_from(scripts.len()).unwrap_or(u32::MAX));
    for &(init, qname, class) in &scripts {
        u30(&mut out, init);
        u30(&mut out, 1);
        u30(&mut out, qname);
        out.push(CLASS_TRAIT);
        u30(&mut out, 0);
        u30(&mut out, class);
    }
    write_bodies(&mut out, &bodies);
    out
}

#[cfg(test)]
mod tests {
    use super::{classes, u30};

    /// The chain the game's button classes stand on.
    const CHAIN: [(&str, &str); 7] = [
        ("", "Object"),
        ("flash.events", "EventDispatcher"),
        ("flash.display", "DisplayObject"),
        ("flash.display", "InteractiveObject"),
        ("flash.display", "DisplayObjectContainer"),
        ("flash.display", "Sprite"),
        ("mx.core", "SpriteAsset"),
    ];

    /// Integers take one byte up to 127 and grow seven bits a byte.
    #[test]
    fn integers_grow_by_seven_bits() {
        let mut out = Vec::new();
        u30(&mut out, 5);
        u30(&mut out, 300);
        u30(&mut out, 1 << 21);
        assert_eq!(out, [5, 0xAC, 0x02, 0x80, 0x80, 0x80, 0x01]);
    }

    /// One class is written exactly as the game's compiler writes it:
    /// the class's script, its two empty methods and their scope depths.
    #[test]
    fn writes_one_class_as_the_compiler_does() {
        let block = classes(&[("pkg.icons", "Main_Button_1000")], &CHAIN);
        assert_eq!(&block[..4], &[16, 0, 46, 0]);
        let tail: &[u8] = &[
            0x01, 0x01, 0x01, 0x0A, 0x0B, 0x06, 0xD0, 0x30, 0xD0, 0x49, 0x00, 0x47, 0x00, 0x00,
        ];
        let at = block
            .windows(tail.len())
            .position(|window| window == tail)
            .expect("the constructor's body");
        assert!(at > 0);
        let statics: &[u8] = &[0x00, 0x01, 0x01, 0x09, 0x0A, 0x03, 0xD0, 0x30, 0x47];
        assert!(block.windows(statics.len()).any(|window| window == statics));
        let script = block
            .windows(4)
            .position(|window| window == [0x02, 0x02, 0x01, 0x01])
            .expect("the script's body");
        assert_eq!(block[script + 4], 9);
        let names = block
            .windows(b"Main_Button_1000".len())
            .filter(|window| *window == b"Main_Button_1000")
            .count();
        assert_eq!(names, 2);
        assert!(
            block
                .windows(b"pkg.icons:Main_Button_1000".len())
                .any(|w| w == b"pkg.icons:Main_Button_1000")
        );
    }

    /// Many classes share the pool and each gets three methods.
    #[test]
    fn shares_the_pool_between_classes() {
        let texts: Vec<String> = (1000..1200).map(|n| format!("Main_Button_{n}")).collect();
        let qualified: Vec<(&str, &str)> = texts
            .iter()
            .map(|text| ("pkg.icons", text.as_str()))
            .collect();
        let block = classes(&qualified, &CHAIN);
        let one = classes(&qualified[..1], &CHAIN);
        assert!(block.len() < one.len() * 200);
        let dispatchers = block
            .windows(b"EventDispatcher".len())
            .filter(|window| *window == b"EventDispatcher")
            .count();
        assert_eq!(dispatchers, 1);
        if let Ok(path) = std::env::var("RAVANA_ABC_OUT") {
            std::fs::write(path, &block).unwrap();
        }
    }
}
