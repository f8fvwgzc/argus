; Java: added in front of the crate's query. `new Cart()` calls the class.

(constructor_declaration name: (identifier) @name) @definition.method
(enum_declaration name: (identifier) @name) @definition.enum
(record_declaration name: (identifier) @name) @definition.class
(object_creation_expression type: (type_identifier) @name) @reference.call

; The body of an anonymous class: its methods are methods, not functions of the file.
(object_creation_expression "new" @name (class_body)) @definition.anonymous

; What a class extends and implements.
(superclass [(type_identifier) (scoped_type_identifier) (generic_type)] @name) @reference.base
(super_interfaces (type_list [(type_identifier) (scoped_type_identifier) (generic_type)] @name)) @reference.base
(extends_interfaces (type_list [(type_identifier) (scoped_type_identifier) (generic_type)] @name)) @reference.base
