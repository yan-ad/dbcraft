CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT, country TEXT, plan TEXT);
INSERT INTO customers VALUES
(1, 'Olivia Rhye', 'olivia@acme.io', 'United States', 'Enterprise'),
(2, 'Phoenix Baker', 'phoenix@layers.design', 'Australia', 'Pro'),
(3, 'Lana Steiner', 'lana@sisyphus.com', 'Germany', 'Pro'),
(4, 'Demi Wilkinson', 'demi@catalog.studio', 'United Kingdom', 'Starter'),
(5, 'Drew Cano', 'drew@circooles.com', 'Canada', 'Enterprise'),
(6, 'Andi Lane', 'andi@hourglass.app', 'Indonesia', 'Pro'),
(7, 'Natali Craig', 'natali@command.dev', 'France', 'Starter'),
(8, 'Orlando Diggs', 'orlando@quotient.co', 'United States', 'Pro'),
(9, 'Rani Putri', 'rani@studio.id', 'Indonesia', 'Enterprise'),
(10, 'Noah Williams', 'noah@layers.design', 'New Zealand', 'Starter'),
(11, 'Sofia Chen', 'sofia@acme.io', 'Singapore', 'Pro'),
(12, 'Arjun Patel', 'arjun@catalog.studio', 'India', 'Pro');
CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER REFERENCES customers(id), total REAL, status TEXT);
INSERT INTO orders VALUES
(1001, 1, 249.00, 'Paid'), (1002, 3, 89.00, 'Paid'),
(1003, 6, 149.00, 'Pending'), (1004, 5, 599.00, 'Paid'),
(1005, 9, 349.00, 'Paid'), (1006, 2, 49.00, 'Refunded'),
(1007, 11, 129.00, 'Paid'), (1008, 8, 199.00, 'Pending');
CREATE TABLE products (id INTEGER PRIMARY KEY, name TEXT, price REAL, stock INTEGER);
INSERT INTO products VALUES
(1, 'Workspace license', 49.00, 200),
(2, 'Team license', 149.00, 80),
(3, 'Enterprise license', 599.00, 25);
