# Classes and Objects

**Status:** Old toolchain (compiler 0.33.204)
**Mirrors:** new specs language/types/classes.md (working specs copied 2026-12-04)
**Audience:** Clean developers, compiler maintainers.
**Scope:** Class definition, visibility, constructors, inheritance, capabilities (`can`), static methods and companion access.
**Related:** [Language Specification 1.0 — Classes and Objects (archived)](../../archive/specification-1.0/15-classes-and-objects.md), [grammar.ebnf §6.3–6.4](../../../spec/grammar/grammar.ebnf), [Semantic Rules — Class Rules](../semantics.md), gap report [`convergence/gaps/classes.md`](../../../convergence/gaps/classes.md).

**In short:** a class groups fields and the methods that work on them. Everything in a class is private unless it sits in a `public:` sub-section. A class can inherit from one parent with `is` and promise a set of methods with `can`. A field without a value gets one from the constructor. A class with no constructor gets an automatic one that takes its fields.

Examples below are indented with spaces for display; the old compiler accepts tabs only (`SYN003`). In a file, `start:` comes before every `class` and `can` block (`SYN007`).

Classes are the main home for domain behavior in Clean.

**Guidance:**
- Long-lived behavior and stateful logic should be expressed as class methods
- Application behavior (update, render, interaction, I/O coordination) naturally lives in classes
- Entry blocks (`start:`) should delegate to classes rather than implement domain logic directly
- Clean does not require all logic to be object-oriented, but encourages classes as the natural home for complex or evolving behavior

## Class Definition

**All class methods must be declared within a `functions:` block:**

```clean
start:
    Point p = Point(3, 4)
    print(p.distanceFromOrigin())      // 5
    p.move(1, -2)
    print(p.x)                         // 4

class Point
    public:
        integer x
        integer y

    constructor(integer startX, integer startY)
        x = startX
        y = startY

    functions:
        public:
            number distanceFromOrigin()
                return math.sqrt(x * x + y * y)

            void move(integer dx, integer dy)
                x = x + dx
                y = y + dy
```

**A field declared without a value must get one from the constructor.** A written constructor sets every such field on every path through its body; a path that leaves one unset is `CLASS012` (`The constructor of 'Point' does not set field 'y' on every path`). A path that ends in `error(...)` needs no value; a `return` before the field is set does. Setting the field in a method the constructor calls does not count. A field's starting value may use an earlier field (`integer total = first * 3`).

```clean
class Point
    public:
        integer x
        integer y

    constructor(boolean origin)
        if origin
            x = 0
            y = 0
        else
            x = 1          // CLASS012: y is not set on this path
```

A field and a method of one class never share a name, inherited fields included: inside the class a plain name means one thing (`CLASS003`, "'size' in class 'Box' names both a field and a method: give one of them another name").

A class name has at least two characters: `class P` is `SEM025`, because a one-letter type name is a type parameter.

> **Decided:** a field without a starting value is set by the constructor on every path (decision 2.10, CLS-03). The automatic constructor sets it from its argument.

## Visibility

Everything is **private by default**. A name is public only when it is declared inside a `public:` sub-section:

- A **field** is public inside a `public:` sub-section of the class body.
- A **method** is public inside a `public:` sub-section of the class's `functions:` block.
- A **top-level function** is public inside a `public:` sub-section of the file's `functions:` block.

There is no `private` keyword. Reading a private field or calling a private method from outside its class is `SEM005` (`'balance' is private and cannot be accessed from outside 'Acc'`). A child class that uses its parent's private field or method also gets `SEM005` (`Private members are not inherited`).

A class body has one `public:` section for fields, and a `functions:` block one for methods; a second one is `SYN002` ("a class body has one `public:` section: this is a second one"). The same holds for a top-level `functions:` block.

A `private:` sub-section is `SYN002` ("`private:` is not a class section"): members outside `public:` are private already.

> **Decided:** there is no `private:` section; only `public:` sections exist (decision CLS-13).

> **Decided:** one `public:` section per class body and per `functions:` block (decision CLS-12).

## Automatic Constructor

A class that declares no constructor gets one automatically. It takes the class's fields as parameters, in the order the fields are written, under their own names; a field with a starting value becomes a parameter with that default, and an optional field without one (`integer? id`) a parameter that defaults to `none`. A call may name its arguments, in the file that declares the class or in any other file of the build.

```clean
start:
    Person a = Person("Alice", 30)                          // country is "unknown"
    Person b = Person(name: "Bob", age: 41, country: "PE")  // named arguments
    print("{a.name} {a.country}")                           // Alice unknown

class Person
    public:
        string name
        integer age
        string country = "unknown"
```

- The automatic constructor takes every field, private ones included: it is how a field gets its first value. Static fields are not parameters.
- A child class's automatic constructor takes its parent's fields first, then its own. It hands the parent's to the parent's automatic constructor, so a private field of the parent is set too.
- When the parent declares its own constructor, the child declares one too and calls `base(...)` (`CLASS011`); there is no automatic constructor then.
- Its parameters carry the field names, so a call can name them. The rule that a parameter never shares a field's name (`CLASS008`) is about the parameters you write; the automatic constructor is not written.
- A call with too many arguments, or with some but not all of the fields that have no starting value, is `FUNC002`.
- A class whose parent is declared in another file gets no automatic constructor (it keeps the zero-argument one).

**`Person()` with no arguments follows the same rules:** it builds the object only when every field has a starting value. When some do not, it is `FUNC002` ("'Person' needs a value for 'name', 'age': its fields have no starting value"); `cln migrate` passes the zero values the old form left in them (`Person(name: "", age: 0)`).

**There is no constructor without a body.** `constructor(integer x, integer y)` with nothing under it is `SYN002` ("A constructor without a body was removed: the automatic constructor takes the fields, or write a body"). `cln migrate` removes it when the automatic constructor takes the same arguments, and otherwise writes the constructor with a body that sets the fields.

A class has **one constructor**. A second `constructor` is `CLASS003` ("A class has only one constructor: this is a second one"); optional arguments come from default parameter values.

Every class also has a built-in `ClassName.fromData(value)`, which builds an instance from an `any` holding a pairs without running the constructor ([Type System — `fromData`](type-system.md#whole-objects-fromdata)), unless the class declares its own `fromData`.

> **Decided:** one constructor per class (decision CLS-14).

> **Decided:** a class without a constructor gets the automatic one from its fields, named arguments allowed; the body-less constructor was removed (decision 2.10, CLS-01, CLS-02).

## Classes that hold a value of any type

There are no generic classes (`class Box<T>` is `SYN002`). A class that must hold a value whose type is not known uses an `any` field:

```clean
start:
    Container box = Container(42)
    integer n = box.get().asInteger() onError 0
    print(n)                     // 42

class Container
    any value

    constructor(any initial)
        value = initial

    functions:
        public:
            any get()
                return value

            void set(any newValue)
                value = newValue
```

The value is taken out with a conversion: `integer n = box.get()` without `asInteger()` is `SEM023` ([The `any` type](type-system.md#the-any-type)).

## Inheritance

Clean Language supports single inheritance using the `is` keyword. Child classes inherit all public fields and methods from their parent class.

```clean
start:
    Circle c = Circle("red", 2.0)
    print(c.getInfo())           // red circle, area 12.56636
    Shape s = c
    print(s.describe())          // [shape]

class Shape
    public:
        string color

    constructor(string colorParam)
        color = colorParam          // the field by its plain name

    functions:
        public:
            string getColor()
                return color
            string describe()
                return "shape"

class Circle is Shape
    public:
        number radius

    constructor(string colorParam, number radiusParam)
        base(colorParam)            // call parent constructor with base
        radius = radiusParam

    functions:
        public:
            number area()
                return 3.14159 * radius * radius

            string getInfo()
                return color + " circle, area " + area().toString()
            string describe()
                return "[" + base.describe() + "]"
```

### Inheritance Features

- **Syntax**: `class Child is Parent`. A parent that is not a class (a core type, a capability, an unknown name) is `CLASS001`.
- **Base Constructor**: `base(args...)` calls the parent constructor. When the parent has a written constructor, the child's constructor calls it explicitly, `base()` included; leaving it out is `CLASS011` ("Constructor of 'Dog' must call `base()` first: 'Animal' has a written constructor", or "... must call base(...): the constructor of 'Animal' needs arguments"). `cln migrate` writes the `base()` a parent without arguments used to get automatically. A parent with the automatic constructor needs no `base(...)`.
- **A child with no constructor at all** whose parent declares a constructor is `CLASS011` ("Class 'Kid' must declare a constructor that calls base(...): 'Labeled' has a constructor"): the child declares a constructor and calls `base(...)` in it.
- **Implicit Context and Name Safety**: no `this`, no `self`, and no parameter named like a field — see [Implicit Context Rules](#implicit-context-rules)
- **Method Inheritance**: Child classes inherit all public methods from parent classes
- **Field Inheritance**: Child classes inherit all public fields from parent classes; private members are not inherited (`SEM005`)
- **Method Overriding**: a method with the same name overrides the parent's. The object's own class decides which runs, also through a parent-typed variable. An override has the same parameter and return types (`CLASS013`), and an override of a public method is public (`SEM006`). Private methods are not overridden.
- **Parent's method**: `base.method(args)` runs the nearest ancestor's version on the same object.

> **Decided:** the child writes `base(...)` explicitly when the parent has a written constructor (decision 2.11 of batch 2, CLS-06).

> **Decided:** the override rules (same parameter and return types, a public method stays public, private methods are not overridden) and `base.method()` stay as in old (batch 2 Group 1, CLS-17).

### Implicit Context Rules

Clean Language has no `this` and no `self`. Inside a class, fields and methods are reached by their plain names:

- ✅ `color = colorParam` (field assignment)
- ✅ `return color` (field access)
- ✅ `radius = radiusParam` (works in child classes too)
- ✅ `area()` (the class calls its own method by its plain name)
- ❌ `this.color` — `SYN002` (`` `this` is not used in Clean: refer to the field or method by its name ``)
- ❌ A parameter of a method or a constructor never has the same name as a field of its class (`CLASS008`).

A plain name is looked up in this order: local variables and parameters; the class's own fields and methods (inherited public ones included); top-level functions and state.

A field or method may be named with a keyword (`error`, `state`, `start`, `can`, `print`, `class`), but never with a value or operator word: `true`, `false`, `none`, `not`, `and`, `or`, `is`, `isnt`, `default`, `onError`, `if`, `base` (`SYN009`). Inside the class the member is used by its plain name (`error = e`, `return start + 1`); outside, after a dot (`job.error`, `job.start`). A word that only starts or joins a statement (`return`, `while`, `iterate`, `else`, `in`, `to`, ...) can name a member, but is reached only after a dot.

> **Decided:** members may be named with keywords except the value and operator words; plain name inside the class, after a dot outside (decision 2.12, CLS-16).

## Capabilities (`can`)

A **capability** describes something a class can do. It is a named contract of methods that any class may claim to fulfil. When a class declares `can Draw`, it promises to provide every method the `Draw` capability requires, and becomes usable anywhere a value of type `Draw` is expected.

### Declaring a capability

```clean
can Draw:
    void draw()

can Describe:
    string describe()
    string tag()
```

Each item in a `can:` block is a method signature, written type-first like every function — a return type (`void` when the method returns nothing), a name and a parameter list — with **no body** under it. Every method a capability declares is required of every class that claims it. Behavior two classes share goes in a parent class or a function, not in the capability.

- A body under a signature is `SYN002`: ``A capability lists signatures only: `tag` has a body; write the body in each class that claims the capability (or in a parent class or a function)``. `cln migrate` lists it as a to-do (rule `capability-body`).
- A signature without a return type (`draw()`) is `SYN002`; `cln migrate` writes `void` (rule `return-type`).
- A field inside a `can:` block is `SYN002`.

### Claiming a capability

```clean
start:
    Circle c = Circle(1.0)
    c.draw()                     // circle
    print(c.tag())               // [circle]

can Draw:
    void draw()

can Describe:
    string describe()
    string tag()

class Shape
    public:
        string color = "x"

class Circle is Shape can Draw, Describe
    public:
        number radius

    constructor(number r)
        radius = r

    functions:
        public:
            void draw()
                print("circle")
            string describe()
                return "circle"
            string tag()
                return "[" + describe() + "]"
```

Order: `class Name [is Parent] [can C1, C2, ...]`; `can` before `is` is `SYN002`. A missing required method is `SEM011`, and so is a method that fulfils a capability but is private (`capability methods belong under functions: public:`).

Capabilities are **nominal**: a class that happens to have a `draw()` method does *not* have the `Draw` capability. It must say `can Draw`.

**Naming convention.** Prefer bare verbs: `can Draw`, `can Print`, `can Close`. Not enforced.

### Using a capability as a type

Capability names may appear anywhere a type is expected:

```clean
start:
    Circle c = Circle()
    Square sq = Square()
    list<Draw> things = [c, sq]
    renderAll(things)            // circle, square

can Draw:
    void draw()

class Circle can Draw
    functions:
        public:
            void draw()
                print("circle")

class Square can Draw
    functions:
        public:
            void draw()
                print("square")

functions:
    void renderAll(list<Draw> things)
        iterate item in things
            item.draw()
```

Dispatch is **dynamic**: each object carries a 4-byte class id, and a call through a capability type switches on it.

### Interaction with inheritance

- A class inherits every capability its parent has.
- A child class may claim additional capabilities beyond its parent's.
- A capability method implemented on the parent satisfies the capability for the child, unless the child overrides it.

### What capabilities are not

- Not classes: `Draw()` is `FUNC001`.
- Not structural: a class must explicitly claim the capability.
- Not generic: `can Compare<T>:` is `SYN002`.
- Not composable: `can Fancy is Draw:` is `SYN002`.
- Not free of behavior: unlike new, a `can:` block may carry default bodies (see above). It cannot hold fields.

## Object Creation and Usage

```clean
start:
    Point point = Point(3, 4)
    number distance = point.distanceFromOrigin()   // call: parentheses required
    point.move(1, -2)
    integer xCoord = point.x                       // public field
```

An object with no `toString()` of its own prints as the name of its own class (`Dog`), also through a parent-typed variable.

## Static Methods

A method can be called on the class name when it does not use the object:

```clean
start:
    print(MathUtils.add(5.0, 3.0))          // 8
    User u = User("Al", 3)
    print(u.getInfo())                      // User: Al, Age: 3
    print(User.isValidAge(30))              // true

class MathUtils
    functions:
        public:
            number add(number a, number b)
                return a + b

class User
    string name
    integer age

    constructor(string userName, integer userAge)
        name = userName
        age = userAge

    functions:
        public:
            string getInfo()
                return "User: {name}, Age: {age}"

            boolean isValidAge(integer candidate)
                return candidate >= 0 and candidate <= 150
```

**Rules for Static Methods:**
- `ClassName.method()` reaches only methods under `functions: public:` from outside the class (`SEM005`).
- The method may not read or write a field of the object (own or inherited), call a method of the object that does, or be `toString()`. Otherwise it is `CLASS009` (`'getInfo()' needs a User object: create one (`User u = User()`) and call `u.getInfo()`).
- The same method can also be called on an object (`u.isValidAge(200)`).
- Method calls require parentheses.

## Companion Access

There is no general companion access. `Rectangle.factory.unitSquare()`, where `factory` is a field of `Rectangle`, is `SEM001` (`Undefined variable: Rectangle`). A method of another class is called on that class's own name (`RectangleFactory.unitSquare()`).

The one class-to-companion form is the data library's: an entity class `User` reaches its `UserData` companion as `User.data` (`User.data.findByEmail(...)`), see [Data](../../libraries/data.md).

> **Decided:** no general `ClassName.field.method()` companion access; call the other class by its own name. `User.data` paired with `UserData` is the data library's form (batch 2 Group 1 CLS-09, third way; decision 4.3).

## Design Philosophy: Flexible Organization

Clean supports both class-based organization and top-level functions, and both can be mixed in one program.

### Class-Based Organization (Recommended for complex projects)

Related methods are grouped in one class and called as `Class.method()` or `object.method()`. Methods outside `public:` can only be called inside the class.

```clean
class Calculator
    functions:
        public:
            number calculateTax(number amount)
                return amount * 0.15

            string formatResult(number value)
                return "Result: " + value.toString()
```

### Top-Level Functions (Suitable for simpler projects)

```clean
start:
    number tax = calculateTax(100.0)
    string result = formatResult(tax)
    print(result)                // Result: 15

functions:
    number calculateTax(number amount)
        return amount * 0.15

    string formatResult(number value)
        return "Result: " + value.toString()
```

`start:` comes before `functions:` in the old toolchain (decided in batch 1, 2.1).
