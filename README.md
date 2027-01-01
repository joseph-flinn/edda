# edda - Evoluationary Database Design Automator

This is a CLI tool that support the automation of [evoluationary database
design](https://martinfowler.com/articles/evodb.html).

## Install

```
cargo install --git https://github.com/joseph-flinn/edda   # from GitHub
cargo install --path .                                     # from a local clone
```

**Supported databases:** SQLite and Cloudflare D1. PostgreSQL is planned.


## Evolutionary Database Design (EDD)

EDD describes a process where the database schema is continuously updated while
still ensuring compatibility with older releases by defining a database
transition phases. It supports:

**Zero-downtime deployments:** Which means that multiple versions of the
  application will be running concurrently during the deployment window.
**Code rollback:** Critical defects in code should be able to be rolled back to
  the previous version.

The main reason for using evolutionary database design is to help decouple
database schema deploys from application deploys. Some applications are highly
coupled to their database schema and procedures. In such cases, any given state
of the database must support the current application code and the previous
version, which allows rollbacks when deploying.


## Design

Database changes can be categorized into two categories: destructive and
non-destructive changes. A destructive change prevents existing functionality
from working as expected without an accompanying code change. A non-destructive
change is the opposite: a database change that does not require a code change
to allow the non-application to continue working as expected.

### Non-destructive changes

Many database changes can be designed in a backwards compatible manner by using
a mix of nullable fields and default values in the database tables, views, and
stored procedures. This ensures that the stored procedures can be called
without the new columns and allow them to run with both the old and new code.

### Destructive changes

Any change that cannot be done in a non-destructive manner is a destructive
change. This can be as simple as adding a non nullable column where the value
needs to be computed from existing fields, or renaming an existing column. To
handle destructive changes it's necessary to break them up into three phases:
_Start_, _Transition_, and _End_ as shown in the diagram below.


![Refactoring Phases](./docs/assets/edd.png)

It's worth noting that the _Refactoring Phases_ are usually rolling, and the
_End phase_ of one refactor is the _Transition phase_ of another. The table
below details which application releases needs to be supported during which
database phase.

| Database Phase | Release X | Release X+1 | Release X+2 |
| -------------- | --------- | ----------- | ----------- |
|          Start | :white_check_mark: | :x: | :x: |
|     Transition | :white_check_mark: | :white_check_mark: | :x: |
|          Start | :x: | :white_check_mark: | :white_check_mark: |


## Migrations

The three different migrations described in the diagram above are, _Initial
migration_, _Transition migration_ and _Finalization migration_.

### Initial migration

The initial migration runs before the code deployment, and its purpose is to
add support for _Release X+1_ without breaking support of _Release X_. The
migration should execute quickly and not contain any costly operations to
ensure zero downtime.

### Transition migration

The transition migration are run sometime during the transition phase, and
provides an optional data migration should it be too slow or put too much load
on the database, or otherwise make it unsuitable for the _Initial migration_.

- Compatible with _Release X_ **and** _Release X+1_ application.
- Only data population migrations may be run at this time, if they are needed
  + Must be run as a background task during the _Transition phase_.
  + Operation is batched or otherwise optimized to ensure the database stays responsive.
- Schema changes are NOT to be run during this phase.

### Finalization migration

The finalization migration removes the temporary measurements that were needed
to retain backwards compatibility with _Release X_, and the database schema
henceforth only supports _Release X+1_. These migrations are run as part of the
deployment of _Release X+2_.


## Example

Let's look at an example, the rename column refactor is shown in the image below.

![EDD Example](./docs/assets/edd-example.png)

In this refactor we rename the column `Fname` in the `Customer` table to
`FirstName`.  This could easily be achieved using a regular `Alter Table`
statement but that would break compatibility with existing running code.
Instead let's look at how we can incrementally refactor this table.

We will begin by creating a migration which adds the column `FirstName` to the
`Customer` Table. At the same time we will also update the Stored Procedures to
sync the content between `FName` and `FirstName` which ensures both the old and
new server releases can run at the same time. The sync code is highlighted in
the code snippet below.

Afterwards the new server version will be deployed, once everything checks out
the existing data will be migrated using a _Data Migration_ script. Which
essentially copies the `FName` to `FirstName` columns.

Lastly the _Second Migration_ will be run which removes the old column and
updates the Stored Procedure to remove the synchronization logic.


## App + DB Deployment Orchestration

There are some important constraints to the implementation of the process:

- Production environments are required to be on at all times
- Minimization of manual steps in the process

The process to support all of these constraints is a complex one. Below is an
image of a state machine that will hopefully help visualize the process and
what it supports. It assumes that all database changes follow the standards
that are laid out in the **Migrations** section.

![edd-orchestration](./docs/assets/edd-orchestration.png)


## Online Environments

Schema migrations and data migrations as just migrations. The underlying
implementation issue is orchestrating the runtime constraints on the migration.
Eventually, all migrations will end up in `./migrations`. However, to
orchestrate the running of _Transition_ and associated _Finalization_
migrations, they are kept outside of `./migrations` until the correct timing.

In environments with always-on applications, _Transition_ scripts must be run
after the new code has been rolled out. To execute a full deploy, all new
migrations in `./migrations` are run, the new code is rolled out, and then all
_Transition_ migrations in the `./transition_migrations` directory are run as
soon as all of the new code services are online. In the case of a critical
failure after the new code is rolled out, a Rollback would be conducted (see
**Rollbacks** below). _Finalization_ migrations will not be run until the start
of the next deploy when they are moved into `./migrations`.

After this deploy, to prep for the next release, all migrations in
`./transition_migrations` are moved to `./migrations` and then all migrations
in `./finalization_migrations` are moved to `./migrations`, conserving their
execution order for a clean install. `edda` can be used to automate the
movement of migration files.

The next deploy will pick up the newly added migrations in `./migrations` and
set the previously repeatable _Transition_ migrations to no longer be
repeatable, execute the _Finalization_ migrations, and then execute any new
migrations associated with the code changes that are about to go out.


## Rollbacks

In the event a failed release, the previous version of the application can be
re-deployed. The database will stay in the transition phase until a patch can
be released, and the server can be updated. Once a patch is ready to go out,
the _Transition_ migrations are rerun to verify that the DB is in the state
that it is required to be in.

Should a feature need to be completely pulled, a new migration needs to be
written to undo the database changes and the future migration will also need to
be updated to work with the database changes. This is generally not recommended
since pending migrations (for other releases) will need to be revisited.


## Resources 

For additional details of `edda`, see these posts:

- https://joseph.flinnlab.com/posts/scalable-dev-edd
- https://joseph.flinnlab.com/posts/scalable-dev-edd-always-on

